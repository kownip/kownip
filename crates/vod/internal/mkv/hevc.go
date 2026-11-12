package mkv

import (
	"encoding/binary"
	"fmt"

	"github.com/kownip/vod/internal/codec"
)

// CompleteHEVCConfig recovers parameter sets from a length-prefixed access unit
// when a Matroska muxer stored an empty hvcC in CodecPrivate. Preserve complete
// configurations byte for byte; do not publish a partial repair.
func CompleteHEVCConfig(extra, sample []byte) ([]byte, error) {
	cfg, err := codec.ParseHVCC(extra)
	if err != nil {
		return nil, err
	}
	if len(extra) != 23 || extra[22] != 0 {
		return extra, nil
	}
	sets := make(map[byte][][]byte)
	width := int(cfg.NALPacketSizeLength)
	for len(sample) > 0 {
		if len(sample) < width {
			return nil, fmt.Errorf("mkv: truncated HEVC NAL length")
		}
		var n uint64
		for _, b := range sample[:width] {
			n = n<<8 | uint64(b)
		}
		sample = sample[width:]
		if n < 2 || n > uint64(len(sample)) {
			return nil, fmt.Errorf("mkv: invalid HEVC NAL length %d", n)
		}
		unit := sample[:int(n)]
		typ := (unit[0] >> 1) & 63
		if typ >= 32 && typ <= 34 {
			if n > 65535 {
				return nil, fmt.Errorf("mkv: HEVC parameter set too large")
			}
			sets[typ] = append(sets[typ], unit)
		}
		sample = sample[int(n):]
	}
	for typ := byte(32); typ <= 34; typ++ {
		if len(sets[typ]) == 0 || len(sets[typ]) > 65535 {
			return nil, fmt.Errorf("mkv: missing or excessive HEVC parameter sets of type %d", typ)
		}
	}
	out := append([]byte(nil), extra...)
	out[22] = 3
	for typ := byte(32); typ <= 34; typ++ {
		out = append(out, 0x80|typ) // array_completeness
		out = binary.BigEndian.AppendUint16(out, uint16(len(sets[typ])))
		for _, unit := range sets[typ] {
			out = binary.BigEndian.AppendUint16(out, uint16(len(unit)))
			out = append(out, unit...)
		}
	}
	return out, nil
}
