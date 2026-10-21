// Length-prefixed to Annex-B conversion with AUD injection: the video
// filter in the TS chain.
//
// Port of vod/hls/mp4_to_annexb_filter.c
// (reference/nginx-vod-module/vod/hls/mp4_to_annexb_filter.c). The C is a
// streaming state machine (STATE_PACKET_SIZE/NAL_TYPE/COPY/SKIP) because
// frames arrive in fragments; Go holds whole frames, so the same transform
// runs as one function over the frame bytes — same output bytes, no states.
//
// Rules (all measured against :8001 video PES payloads):
//   - every frame gains an AUD first: 00 00 00 01 09 F0 (AVC) or
//     00 00 00 01 46 01 50 (HEVC); AUDs already in the source are SKIPPED,
//     not copied (mp4_to_annexb_write, STATE_NAL_TYPE branch);
//   - key frames inline the flattened codec setup (avcC SPS/PPS, hvcC arrays
//     in box order, each with a 4-byte marker) right after the AUD
//     (mp4_to_annexb_start_frame);
//   - the first NAL of a frame takes a 4-byte marker, the rest a 3-byte
//     marker (first_frame_packet in mp4_to_annexb_write);
//   - when the NAL length field is 4 bytes and the converted frame comes out
//     short (skipped source AUDs), the tail is zero-padded to the calculated
//     size (mp4_to_annexb_flush_frame). A frame that overruns is
//     VOD_UNEXPECTED.
package mpegts

import (
	"fmt"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

// avcAUD ports avc_aud_nal_packet, hevcAUD ports hevc_aud_nal_packet
// (mp4_to_annexb_filter.c:48-49).
var (
	avcAUD     = []byte{0x00, 0x00, 0x00, 0x01, 0x09, 0xf0}
	hevcAUD    = []byte{0x00, 0x00, 0x00, 0x01, 0x46, 0x01, 0x50}
	nalMarker4 = []byte{0x00, 0x00, 0x00, 0x01}
)

// annexB holds the per-track conversion parameters from
// mp4_to_annexb_set_media_info (mp4_to_annexb_filter.c:62-111).
type annexB struct {
	nalLen    uint32
	unitMask  uint8
	audType   uint8
	aud       []byte
	extraData []byte // flattened setup, inlined on key frames
}

// newAnnexB ports mp4_to_annexb_set_media_info: unit masks per codec (AVC
// 0x1F/AUD 9, HEVC 0x7E/AUD 0x46>>... i.e. (HEVC_NAL_AUD_NUT<<1)), the NAL
// length from the codec setup, and the flattened extra data (the TS request
// parses PARSED extra data: avcC/hvcC as Annex-B NAL units, from
// codec_config_avcc/hevc_get_nal_units). A NAL length outside 1..4 is
// VOD_BAD_DATA.
func newAnnexB(info *media.MediaInfo) (*annexB, error) {
	a := &annexB{}
	switch info.CodecID {
	case media.CodecAVC:
		cfg, err := codec.ParseAVCC(info.ExtraData)
		if err != nil {
			return nil, err
		}
		a.unitMask = 0x1F
		a.audType = 9 // AVC_NAL_AUD
		a.aud = avcAUD
		a.nalLen = cfg.NALPacketSizeLength
		a.extraData = codec.NALUnitsToAnnexB(cfg)
	case media.CodecHEVC:
		cfg, err := codec.ParseHVCC(info.ExtraData)
		if err != nil {
			return nil, err
		}
		a.unitMask = 0x3F << 1
		a.audType = 35 << 1 // HEVC_NAL_AUD_NUT << 1 == 0x46
		a.aud = hevcAUD
		a.nalLen = cfg.NALPacketSizeLength
		a.extraData = codec.HVCCNALUnits(cfg)
	default:
		return nil, fmt.Errorf("mpegts: video codec %d not supported in TS", info.CodecID)
	}
	if a.nalLen < 1 || a.nalLen > 4 {
		return nil, fmt.Errorf("mpegts: invalid nal packet size length %d", a.nalLen)
	}
	return a, nil
}

// transform ports the mp4_to_annexb start_frame/write/flush_frame sequence
// for one whole frame: AUD, key-frame setup, NAL markers, source-AUD skip,
// trailing zero pad. isKey mirrors output_frame_t.key.
func (a *annexB) transform(frame []byte, isKey bool) ([]byte, error) {
	// Port of the size accounting in mp4_to_annexb_start_frame: the frame
	// grows by the AUD plus, on key frames, the setup.
	out := make([]byte, 0, len(frame)+len(a.aud)+len(a.extraData)+16)
	out = append(out, a.aud...)
	if isKey {
		out = append(out, a.extraData...)
	}
	// frame_size_left tracks the declared input size
	// (mp4_to_annexb_filter.c:142); the flush pads its remainder.
	left := int64(len(frame))
	pos := 0
	first := true
	for pos < len(frame) {
		// STATE_PACKET_SIZE: read the big-endian length.
		if len(frame)-pos < int(a.nalLen) {
			// Truncated length prefix: the C stops at buffer end
			// (breaks out of the state loop with the bytes unconsumed).
			break
		}
		var size uint32
		for i := uint32(0); i < a.nalLen; i++ {
			size = (size << 8) | uint32(frame[pos])
			pos++
		}
		if size == 0 {
			return nil, fmt.Errorf("mpegts: zero size NAL packet")
		}
		// STATE_NAL_TYPE: skip source AUDs (they were already injected).
		if pos >= len(frame) {
			break
		}
		if frame[pos]&a.unitMask == a.audType {
			pos += int(size) // STATE_SKIP_PACKET: consume, copy nothing
			if pos > len(frame) {
				pos = len(frame)
			}
			continue
		}
		if first {
			first = false
			left -= int64(len(nalMarker4))
			out = append(out, nalMarker4...)
		} else {
			// Subsequent NALs take nal_marker + 1, 3 bytes (00 00 01).
			left -= int64(len(nalMarker4) - 1)
			out = append(out, nalMarker4[1:]...)
		}
		// STATE_COPY_PACKET.
		n := int(size)
		if pos+n > len(frame) {
			n = len(frame) - pos
		}
		left -= int64(n)
		out = append(out, frame[pos:pos+n]...)
		pos += n
	}
	// Port of mp4_to_annexb_flush_frame: pad (nal_len == 4 only) or fail on
	// overrun. The C pads with zero_padding; overrun is VOD_UNEXPECTED.
	if a.nalLen == 4 {
		if left < 0 {
			return nil, fmt.Errorf("mpegts: frame exceeded calculated size by %d bytes", -left)
		}
		for ; left > 0; left-- {
			out = append(out, 0)
		}
	}
	return out, nil
}
