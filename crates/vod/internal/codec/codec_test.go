package codec

// Table tests built from REAL BYTES extracted from the corpus
// (tests/corpus/files/*.mp4, non-faststart so moov sits after mdat).
//
// Extraction recipe (see T-CODEC gate):
//	python3 - <<'PY'
//	import struct
//	d = open('tests/corpus/files/avc_aac.mp4','rb').read()
//	i = d.find(b'avcC')
//	size = struct.unpack('>I', d[i-4:i])[0]
//	print(d[i+4:i-4+size].hex())   # avcC payload
//	PY
//
// Observed reference CODECS strings (curl http://127.0.0.1:8001/local/hls/
// content/<file>.mp4/master-v1-a1.m3u8, quoted verbatim and used as
// expectations below):
//
//	avc_aac.mp4:  CODECS="avc1.42c01e,mp4a.40.2"
//	hevc_aac.mp4: CODECS="hvc1.1.6.L63.90,mp4a.40.2"
//	avc_ac3.mp4:  CODECS="avc1.42c01e,ac-3"
//
// The exact expectations asserted are the constants in
// TestCodecNameRealFiles, which were pasted from the curl output in the
// T-CODEC report.

import (
	"bytes"
	"encoding/hex"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func mustDecodeHex(t *testing.T, s string) []byte {
	t.Helper()
	s = strings.Join(strings.Fields(s), "")
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatalf("bad hex literal: %v", err)
	}
	return b
}

// realAVCC is the avcC payload of tests/corpus/files/avc_aac.mp4
// (identical bytes in avc_ac3.mp4). ffprobe: h264 640x360,
// Constrained Baseline, level 30.
const realAVCC = "0142c01effe100196742c01eda0280bfe5c044000003000400000300f03c58ba8001000468ce0fc8"

// realESDS is the esds payload of tests/corpus/files/avc_aac.mp4 (identical
// in hevc_aac.mp4). ffprobe audio: aac LC, 48000 Hz, 2 channels.
const realESDS = "000000000380808025000200048080801740150000000001f4590001f4590580808005119056e500068080800102"

// realDAC3 is the dac3 payload of tests/corpus/files/avc_ac3.mp4.
// ffprobe audio: ac3, 48000 Hz, 1 channel.
const realDAC3 = "100940"

// realDOps is the dOps payload of tests/corpus/files/vp9_opus.mp4.
// ffprobe audio: opus, 48000 Hz, 1 channel.
const realDOps = "000101380000bb80000000"

// realHVCC is the hvcC payload of tests/corpus/files/hevc_aac.mp4
// (2439 bytes). ffprobe video: hevc 640x360, Main, level 63.
const realHVCC = "0101600000009000000000003ff000fcfdf8f800000f04a00001001840010c01ffff01600000030090000003000003003f959409a10001002b42010101600000030090000003000003003fa005020171f2e595952930bc05a020000003002000000303c1a2000100064401c073c18927000109134e0105ffffffffffffffffff0e2ca2de09b51747dbbb55a4fe7fc2fc4e7832363520286275696c642032313529202d20342e312b312d316431313762653a5b4d6163204f5320585d5b636c616e672031362e302e305d5b3634206269745d20386269742b31306269742b3132626974202d20482e3236352f4845564320636f646563202d20436f7079726967687420323031332d3230313820286329204d756c7469636f7265776172652c20496e63202d20687474703a2f2f783236352e6f7267202d206f7074696f6e733a2063707569643d3334206672616d652d746872656164733d3320777070206e6f2d706d6f6465206e6f2d706d65206e6f2d70736e72206e6f2d7373696d206c6f672d6c6576656c3d2d312062697464657074683d3820696e7075742d6373703d31206670733d33302f3120696e7075742d7265733d3634307833363020696e7465726c6163653d3020746f74616c2d6672616d65733d30206c6576656c2d6964633d3020686967682d746965723d31207568642d62643d30207265663d31206e6f2d616c6c6f772d6e6f6e2d636f6e666f726d616e6365206e6f2d7265706561742d6865616465727320616e6e657862206e6f2d617564206e6f2d656f62206e6f2d656f73206e6f2d68726420696e666f20686173683d302074656d706f72616c2d6c61796572733d30206f70656e2d676f70206d696e2d6b6579696e743d3330206b6579696e743d333020676f702d6c6f6f6b61686561643d3020626672616d65733d3320622d61646170743d3020622d707972616d696420626672616d652d626961733d302072632d6c6f6f6b61686561643d35206c6f6f6b61686561642d736c696365733d30207363656e656375743d30206e6f2d686973742d7363656e65637574207261646c3d30206e6f2d73706c696365206e6f2d696e7472612d72656672657368206374753d3332206d696e2d63752d73697a653d3136206e6f2d72656374206e6f2d616d70206d61782d74752d73697a653d33322074752d696e7465722d64657074683d312074752d696e7472612d64657074683d31206c696d69742d74753d302072646f712d6c6576656c3d302064796e616d69632d72643d302e3030206e6f2d7373696d2d7264206e6f2d7369676e68696465206e6f2d74736b6970206e722d696e7472613d30206e722d696e7465723d30206e6f2d636f6e73747261696e65642d696e747261207374726f6e672d696e7472612d736d6f6f7468696e67206d61782d6d657267653d32206c696d69742d726566733d30206e6f2d6c696d69742d6d6f646573206d653d30207375626d653d30206d6572616e67653d35372074656d706f72616c2d6d7670206e6f2d6672616d652d647570206e6f2d686d65206e6f2d77656967687470206e6f2d77656967687462206e6f2d616e616c797a652d7372632d70696373206465626c6f636b3d303a30206e6f2d73616f206e6f2d73616f2d6e6f6e2d6465626c6f636b2072643d322073656c6563746976652d73616f3d30206561726c792d736b69702072736b697020666173742d696e747261206e6f2d74736b69702d66617374206e6f2d63752d6c6f73736c657373206e6f2d622d696e747261206e6f2d73706c697472642d736b697020726470656e616c74793d30207073792d72643d322e3030207073792d72646f713d302e3030206e6f2d72642d726566696e65206e6f2d6c6f73736c65737320636271706f6666733d3020637271706f6666733d302072633d637266206372663d32382e302071636f6d703d302e3630207170737465703d342073746174732d77726974653d302073746174732d726561643d30206970726174696f3d312e3430207062726174696f3d312e33302061712d6d6f64653d312061712d737472656e6774683d302e303020637574726565207a6f6e652d636f756e743d30206e6f2d7374726963742d6362722071672d73697a653d3332206e6f2d72632d677261696e2071706d61783d36392071706d696e3d30206e6f2d636f6e73742d766276207361723d31206f7665727363616e3d3020766964656f666f726d61743d352072616e67653d3020636f6c6f727072696d3d32207472616e736665723d3220636f6c6f726d61747269783d32206368726f6d616c6f633d3020646973706c61792d77696e646f773d3020636c6c3d302c30206d696e2d6c756d613d30206d61782d6c756d613d323535206c6f67322d6d61782d706f632d6c73623d38207675692d74696d696e672d696e666f207675692d6872642d696e666f20736c696365733d31206e6f2d6f70742d71702d707073206e6f2d6f70742d7265662d6c6973742d6c656e6774682d707073206e6f2d6d756c74692d706173732d6f70742d727073207363656e656375742d626961733d302e3035206e6f2d6f70742d63752d64656c74612d7170206e6f2d61712d6d6f74696f6e206e6f2d6864723130206e6f2d68647231302d6f7074206e6f2d6468647231302d6f7074206e6f2d6964722d7265636f766572792d73656920616e616c797369732d72657573652d6c6576656c3d3020616e616c797369732d736176652d72657573652d6c6576656c3d3020616e616c797369732d6c6f61642d72657573652d6c6576656c3d30207363616c652d666163746f723d3020726566696e652d696e7472613d3020726566696e652d696e7465723d3020726566696e652d6d763d3120726566696e652d6374752d646973746f7274696f6e3d30206e6f2d6c696d69742d73616f206374752d696e666f3d30206e6f2d6c6f77706173732d64637420726566696e652d616e616c797369732d747970653d3020636f70792d7069633d31206d61782d617573697a652d666163746f723d312e30206e6f2d64796e616d69632d726566696e65206e6f2d73696e676c652d736569206e6f2d686576632d6171206e6f2d737674206e6f2d6669656c642071702d61646170746174696f6e2d72616e67653d312e3030207363656e656375742d61776172652d71703d30636f6e666f726d616e63652d77696e646f772d6f6666736574732072696768743d3020626f74746f6d3d30206465636f6465722d6d61782d726174653d30206e6f2d7662762d6c6976652d6d756c74692d70617373206e6f2d6d63737466206e6f2d73627263206e6f2d6672616d652d726380"

func TestParseAVCCRealBytes(t *testing.T) {
	cfg, err := ParseAVCC(mustDecodeHex(t, realAVCC))
	if err != nil {
		t.Fatalf("ParseAVCC: %v", err)
	}
	// avcc_config_t header: version 01, profile 42, compat c0, level 1e.
	if cfg.Profile != 0x42 || cfg.ProfileCompat != 0xc0 || cfg.Level != 0x1e {
		t.Fatalf("header = %02x %02x %02x, want 42 c0 1e", cfg.Profile, cfg.ProfileCompat, cfg.Level)
	}
	// (nula_length_size & 3) + 1 = (0xff & 3) + 1.
	if cfg.NALPacketSizeLength != 4 {
		t.Fatalf("NALPacketSizeLength = %d, want 4", cfg.NALPacketSizeLength)
	}
	if len(cfg.SPS) != 1 || len(cfg.PPS) != 1 {
		t.Fatalf("SPS/PPS counts = %d/%d, want 1/1", len(cfg.SPS), len(cfg.PPS))
	}
	// SPS unit: 25 bytes starting 67 42 c0 1e; PPS unit: 68 ce 0f c8.
	if len(cfg.SPS[0]) != 25 || cfg.SPS[0][0] != 0x67 {
		t.Fatalf("SPS[0] len=%d first=%02x, want 25/67", len(cfg.SPS[0]), cfg.SPS[0][0])
	}
	if got := hex.EncodeToString(cfg.PPS[0]); got != "68ce0fc8" {
		t.Fatalf("PPS[0] = %s, want 68ce0fc8", got)
	}
	// Flattened form: 4-byte 00 00 00 01 prefix per unit (the C writes
	// *((uint32_t*)p) = 0x01000000, little-endian bytes).
	flat := NALUnitsToAnnexB(cfg)
	if len(flat) != (4+25)+(4+4) {
		t.Fatalf("flattened len = %d, want 37", len(flat))
	}
	if flat[0] != 0 || flat[1] != 0 || flat[2] != 0 || flat[3] != 1 {
		t.Fatalf("flattened prefix = %x, want 00000001", flat[:4])
	}
	if flat[4] != 0x67 || flat[4+25+4] != 0x68 {
		t.Fatalf("flattened units misplaced: %x", flat)
	}
}

func TestParseAVCCErrors(t *testing.T) {
	for name, data := range map[string][]byte{
		"empty":   {},
		"short":   {0x01, 0x42, 0xc0, 0x1e},
		"nocount": {0x01, 0x42, 0xc0, 0x1e, 0xff},
		"lencut":  {0x01, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0x00},
		"unitcut": {0x01, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0x00, 0x19, 0x67},
	} {
		if _, err := ParseAVCC(data); err == nil {
			t.Fatalf("%s: expected error, got nil", name)
		}
	}
}

func TestParseESDSRealBytes(t *testing.T) {
	payload := mustDecodeHex(t, realESDS)
	objectTypeID, asc, bitrate, err := ParseESDS(payload)
	if err != nil {
		t.Fatalf("ParseESDS: %v", err)
	}
	// DecConfig object_type_id 0x40 => AAC (mp4_parser.c:2787-2797).
	if objectTypeID != 0x40 {
		t.Fatalf("objectTypeID = %#x, want 0x40", objectTypeID)
	}
	// DecSpecificDescr bytes: the AudioSpecificConfig.
	if got := hex.EncodeToString(asc); got != "119056e500" {
		t.Fatalf("asc = %s, want 119056e500", got)
	}
	// avg_bitrate field verbatim (the C copies it into media_info.bitrate,
	// mp4_parser.c:2096, without interpretation).
	if bitrate != 0x1f459 {
		t.Fatalf("bitrate = %#x, want 0x1f459", bitrate)
	}

	cfg, err := ParseAudioSpecificConfig(asc)
	if err != nil {
		t.Fatalf("ParseAudioSpecificConfig: %v", err)
	}
	// 0x11 = 00010 001|1: object type 2 (AAC LC), srate idx 3 (48000),
	// 0x90 top bits: channels 2. ffprobe agrees: aac LC 48000 2ch.
	if cfg.ObjectType != 2 {
		t.Fatalf("ObjectType = %d, want 2", cfg.ObjectType)
	}
	if cfg.SampleRate != 48000 {
		t.Fatalf("SampleRate = %d, want 48000", cfg.SampleRate)
	}
	if cfg.Channels != 2 {
		t.Fatalf("Channels = %d, want 2", cfg.Channels)
	}
}

func TestParseAudioSpecificConfigEscapes(t *testing.T) {
	// object type escape: 11111 (31) then 6 bits 000101 => 32+5 = 37;
	// srate idx 0 (96000); channels 1.
	raw := []byte{0xF8, 0xA0, 0x20}
	cfg, err := ParseAudioSpecificConfig(raw)
	if err != nil {
		t.Fatalf("escape: %v", err)
	}
	if cfg.ObjectType != 37 {
		t.Fatalf("ObjectType = %d, want 37", cfg.ObjectType)
	}
	if cfg.SampleRate != 96000 || cfg.Channels != 1 {
		t.Fatalf("rate/ch = %d/%d, want 96000/1", cfg.SampleRate, cfg.Channels)
	}

	// explicit sample rate: idx 15 then 24-bit 44100 = 0x00AC44, channels 2.
	// Bits: 00010 1111 000000001010110001000100 0010, padded to 5 bytes.
	raw = []byte{0x17, 0x80, 0x56, 0x22, 0x10}
	cfg, err = ParseAudioSpecificConfig(raw)
	if err != nil {
		t.Fatalf("explicit rate: %v", err)
	}
	if cfg.ObjectType != 2 || cfg.SampleRate != 44100 || cfg.Channels != 2 {
		t.Fatalf("got %+v, want obj 2 rate 44100 ch 2", cfg)
	}
}

func TestParseAudioSpecificConfigErrors(t *testing.T) {
	if _, err := ParseAudioSpecificConfig([]byte{}); err == nil {
		t.Fatal("empty: expected error")
	}
	if _, err := ParseAudioSpecificConfig([]byte{0x11}); err == nil {
		t.Fatal("truncated: expected error")
	}
	// reserved sample-rate index 13: no defined rate.
	if _, err := ParseAudioSpecificConfig([]byte{0x16, 0xA0}); err == nil {
		t.Fatal("reserved srate idx: expected error")
	}
}

func TestParseESDSErrors(t *testing.T) {
	if _, _, _, err := ParseESDS([]byte{0, 0, 0}); err == nil {
		t.Fatal("short header: expected error")
	}
	if _, _, _, err := ParseESDS([]byte{0, 0, 0, 0}); err == nil {
		t.Fatal("no descriptor: expected error")
	}
	// First tag is not ES (0x04 DecConfig straight away): the C skips 2 ID
	// bytes and continues (mp4_parser.c:2295-2298). Ported literally.
	payload := mustDecodeHex(t, "0000000004808080174015000000000001f4590001f4590580808005119056e500")
	ot, asc, _, err := ParseESDS(payload)
	if err != nil {
		t.Fatalf("non-ES first tag: %v", err)
	}
	if ot != 0 || asc != nil {
		t.Fatalf("non-ES first tag: got ot=%#x asc=%x, want fail-open zeros", ot, asc)
	}
	// DecSpecific length overruns the buffer: inflate the length varint's
	// final byte (payload offset 34).
	bad := mustDecodeHex(t, realESDS)
	bad[len(bad)-12] = 0x7f
	if _, _, _, err := ParseESDS(bad); err == nil {
		t.Fatal("oversize DecSpecific: expected error")
	}
}

func TestParseHVCCRealBytes(t *testing.T) {
	payload := mustDecodeHex(t, realHVCC)
	if len(payload) != 2439 {
		t.Fatalf("fixture len = %d, want 2439", len(payload))
	}
	cfg, err := ParseHVCC(payload)
	if err != nil {
		t.Fatalf("ParseHVCC: %v", err)
	}
	if cfg.GeneralProfileSpace != 0 || cfg.GeneralProfileIDC != 1 {
		t.Fatalf("profile space/idc = %d/%d, want 0/1 (Main)", cfg.GeneralProfileSpace, cfg.GeneralProfileIDC)
	}
	if cfg.GeneralTierFlag {
		t.Fatal("tier flag set, want L")
	}
	if cfg.LevelIDC != 63 {
		t.Fatalf("level = %d, want 63 (ffprobe level 63)", cfg.LevelIDC)
	}
	if cfg.NALPacketSizeLength != 4 {
		t.Fatalf("NALPacketSizeLength = %d, want 4", cfg.NALPacketSizeLength)
	}
	// VPS (32) + SPS (33) + PPS (34) + prefix SEI (39) arrays.
	for _, typ := range []uint8{32, 33, 34, 39} {
		if len(cfg.Arrays[typ]) == 0 {
			t.Fatalf("no NAL units for type %d", typ)
		}
	}
	total := 0
	for _, arr := range cfg.Arrays {
		for _, u := range arr {
			total += 4 + len(u)
		}
	}
	if total != len(HVCCNALUnits(cfg)) {
		t.Fatal("HVCCNALUnits length mismatch")
	}
	flat := HVCCNALUnits(cfg)
	if flat[0] != 0 || flat[3] != 1 {
		t.Fatalf("flattened prefix = %x, want 00000001", flat[:4])
	}
}

func TestParseHVCCErrors(t *testing.T) {
	if _, err := ParseHVCC([]byte{}); err == nil {
		t.Fatal("empty: expected error")
	}
	if _, err := ParseHVCC(make([]byte, 21)); err == nil {
		t.Fatal("short header: expected error")
	}
	// 22-byte header with no array count byte.
	if _, err := ParseHVCC(make([]byte, 22)); err == nil {
		t.Fatal("no type count: expected error")
	}
}

func TestOpusHeadFromDOpsRealBytes(t *testing.T) {
	dops := mustDecodeHex(t, realDOps)
	head, delay, err := OpusHeadFromDOps(dops)
	if err != nil {
		t.Fatalf("OpusHeadFromDOps: %v", err)
	}
	// dOps: version 00, channels 01, initial_padding 01 38 BE (=312),
	// sample_rate 00 00 bb 80 BE (=48000), gain 00 00, mapping 00.
	// OpusHead: magic + version 1 + channels + LE-swapped fields + 0.
	want := "4f70757348656164" + "01" + "01" + "3801" + "80bb0000" + "0000" + "00"
	if got := hex.EncodeToString(head); got != want {
		t.Fatalf("head = %s, want %s", got, want)
	}
	if len(head) != 19 { // sizeof(opus_extra_data_t), asserted in C too
		t.Fatalf("head len = %d, want 19", len(head))
	}
	// codecDelay = 312 * 1e9 / 48000 (mp4_parser.c:2210).
	if delay != 6500000 {
		t.Fatalf("delay = %d, want 6500000", delay)
	}
	if _, _, err := OpusHeadFromDOps(dops[:10]); err == nil {
		t.Fatal("short dOps: expected error")
	}
}

func TestChannelsFromDAC3RealBytes(t *testing.T) {
	channels, layout := ChannelsFromDAC3(mustDecodeHex(t, realDAC3))
	// bytes 10 09 40: acmod = (0x09>>3)&7 = 1 (mono/stereo? table[1] =
	// MONO), lfeon = (0x09>>2)&1 = 0. ffprobe: 1 channel.
	if channels != 1 {
		t.Fatalf("channels = %d, want 1", channels)
	}
	if layout != ChFrontCenter {
		t.Fatalf("layout = %#x, want %#x (MONO)", layout, uint64(ChFrontCenter))
	}
	// acmod 2 (stereo), lfeon 1 => stereo + LFE = 3 channels.
	channels, _ = ChannelsFromDAC3([]byte{0x00, 0x14})
	if channels != 3 {
		t.Fatalf("stereo+lfe channels = %d, want 3", channels)
	}
	if ch, _ := ChannelsFromDAC3([]byte{0x00}); ch != 0 {
		t.Fatalf("short dac3 channels = %d, want 0 (C leaves unset)", ch)
	}
}

func TestChannelsFromDEC3(t *testing.T) {
	// acmod 7 (5.0, side surrounds) + lfeon 1 => stereo+centre+side pair
	// +LFE = 6 channels.
	channels, layout := ChannelsFromDEC3([]byte{0x00, 0x00, 0x00, 0x0f, 0x00})
	if channels != 6 {
		t.Fatalf("channels = %d, want 6", channels)
	}
	if layout != ChLayout5Point0|ChLowFrequency {
		t.Fatalf("layout = %#x, want %#x", layout, uint64(ChLayout5Point0|ChLowFrequency))
	}
	if ch, _ := ChannelsFromDEC3([]byte{0x00, 0x00, 0x00}); ch != 0 {
		t.Fatalf("short dec3 channels = %d, want 0", ch)
	}
}

func videoInfo(codec media.CodecID, format uint32, extra []byte) *media.MediaInfo {
	return &media.MediaInfo{
		MediaType: media.MediaTypeVideo,
		Format:    format, CodecID: codec,
		ExtraData: extra, Video: &media.VideoInfo{},
	}
}

func audioInfo(codec media.CodecID, format uint32, objectTypeID uint8, extra []byte) *media.MediaInfo {
	return &media.MediaInfo{
		MediaType: media.MediaTypeAudio,
		Format:    format, CodecID: codec,
		ExtraData: extra, Audio: &media.AudioInfo{ObjectTypeID: objectTypeID},
	}
}

// TestCodecNameRealFiles reproduces the exact CODECS strings the reference
// emits (observed via curl, master-v1-a1.m3u8):
//
//	avc_aac.mp4:  CODECS="avc1.42c01e,mp4a.40.2"
//	hevc_aac.mp4: CODECS="hvc1.1.6.L63.90,mp4a.40.2"
//	avc_ac3.mp4:  CODECS="avc1.42c01e,ac-3"
func TestCodecNameRealFiles(t *testing.T) {
	avcc := mustDecodeHex(t, realAVCC)
	hvcc := mustDecodeHex(t, realHVCC)
	_, asc, _, err := ParseESDS(mustDecodeHex(t, realESDS))
	if err != nil {
		t.Fatalf("ParseESDS: %v", err)
	}
	avcCfg, err := ParseAVCC(avcc)
	if err != nil {
		t.Fatalf("ParseAVCC: %v", err)
	}
	hvcCfg, err := ParseHVCC(hvcc)
	if err != nil {
		t.Fatalf("ParseHVCC: %v", err)
	}
	cases := []struct {
		file string
		info *media.MediaInfo
		cfg  any
		want string
	}{
		{"avc_aac video", videoInfo(media.CodecAVC, 0x31637661, avcc), avcCfg, "avc1.42c01e"},
		{"avc_aac video/nocfg", videoInfo(media.CodecAVC, 0x31637661, avcc), nil, "avc1.42c01e"},
		{"avc_aac audio", audioInfo(media.CodecAAC, 0x6134706d, 0x40, asc), nil, "mp4a.40.2"},
		{"hevc_aac video", videoInfo(media.CodecHEVC, 0x31637668, hvcc), hvcCfg, "hvc1.1.6.L63.90"},
		{"hevc_aac video/nocfg", videoInfo(media.CodecHEVC, 0x31637668, hvcc), nil, "hvc1.1.6.L63.90"},
		{"hevc_aac audio", audioInfo(media.CodecAAC, 0x6134706d, 0x40, asc), nil, "mp4a.40.2"},
		{"avc_ac3 video", videoInfo(media.CodecAVC, 0x31637661, avcc), avcCfg, "avc1.42c01e"},
		{"avc_ac3 audio", audioInfo(media.CodecAC3, 0x332d6361, 0, nil), nil, "ac-3"},
	}
	for _, c := range cases {
		if got := CodecName(c.info, c.cfg); got != c.want {
			t.Fatalf("%s: got %q, want %q", c.file, got, c.want)
		}
	}
}

func TestCodecNameCatalog(t *testing.T) {
	cases := []struct {
		name string
		info *media.MediaInfo
		cfg  any
		want string
	}{
		{"vp8", videoInfo(media.CodecVP8, 0, nil), nil, "vp8"},
		{"vp9", videoInfo(media.CodecVP9, 0x39307076, nil), nil, "vp9"},
		{"opus", audioInfo(media.CodecOpus, 0x7375704f, 0, nil), nil, "opus"},
		{"ec3", audioInfo(media.CodecEAC3, 0x332d6365, 0, nil), nil, "ec-3"},
		{"flac", audioInfo(media.CodecFLAC, 0x43614c66, 0, nil), nil, "fLaC"},
		{"vorbis", audioInfo(media.CodecVorbis, 0, 0, nil), nil, "vorbis"},
		// mp4a without ASC bytes: bare object type id.
		{"mp3nodesc", audioInfo(media.CodecMP3, 0x6134706d, 0x69, nil), nil, "mp4a.69"},
		// Dolby Vision: decimal profile.level.
		{"dvh1", &media.MediaInfo{MediaType: media.MediaTypeVideo, Format: 0x31687664,
			CodecID: media.CodecHEVC, Video: &media.VideoInfo{DoviProfile: 5, DoviLevel: 9}}, nil, "dvh1.05.09"},
		// AV1: av1C marker(1)=1 version(7)=1 profile(3)=0 level(5)=8
		// tier(1)=0 high(1)=1 twelve(1)=0 => av01.0.08M.10.
		{"av1", videoInfo(media.CodecAV1, 0x31307661, []byte{0x81, 0x08, 0x48}), nil, "av01.0.08M.10"},
	}
	for _, c := range cases {
		if got := CodecName(c.info, c.cfg); got != c.want {
			t.Fatalf("%s: got %q, want %q", c.name, got, c.want)
		}
	}
	if got := CodecName(videoInfo(media.CodecAVC, 0x31637661, []byte{0x01}), nil); got != "" {
		t.Fatalf("short avcC name = %q, want empty", got)
	}
}

// bitWriter is a test-only MSB-first bit writer for crafting SPS RBSPs.
type bitWriter struct {
	buf []byte
	cur uint8
	n   int // bits in cur
}

func (w *bitWriter) bit(b uint) {
	w.cur = (w.cur << 1) | uint8(b&1)
	w.n++
	if w.n == 8 {
		w.buf = append(w.buf, w.cur)
		w.cur, w.n = 0, 0
	}
}

func (w *bitWriter) bits(v uint, n int) {
	for i := n - 1; i >= 0; i-- {
		w.bit((v >> uint(i)) & 1)
	}
}

func (w *bitWriter) ue(v uint) {
	n := 0
	for t := v + 1; t > 1; t >>= 1 {
		n++
	}
	for i := 0; i < n; i++ {
		w.bit(0)
	}
	w.bit(1)
	w.bits(v+1-(1<<uint(n)), n)
}

func (w *bitWriter) flushRBSP() []byte {
	w.bit(1) // rbsp_stop_one_bit
	for w.n != 0 {
		w.bit(0) // rbsp_alignment_zero_bit
	}
	return w.buf
}

// craftAVCSPS builds a minimal baseline-profile SPS RBSP with the given VUI
// colour description (transfer byte); colourPresent=false omits the VUI.
func craftAVCSPS(transfer byte, colourPresent bool) []byte {
	w := &bitWriter{}
	w.bits(66, 8)                 // profile_idc
	w.bits(0, 8)                  // constraints + reserved
	w.bits(30, 8)                 // level_idc
	w.ue(0)                       // sps_id
	w.ue(0)                       // log2_max_frame_num_minus4
	w.ue(0)                       // pic_order_cnt_type
	w.ue(0)                       // log2_max_pic_order_cnt_lsb_minus4
	w.ue(1)                       // num_ref_frames
	w.bit(0)                      // gaps flag
	w.ue(39)                      // pic_width_in_mbs_minus1 (640)
	w.ue(22)                      // pic_height_in_map_units_minus1 (360)
	w.bit(1)                      // frame_mbs_only_flag
	w.bit(1)                      // direct_8x8_inference_flag
	w.bit(0)                      // frame_cropping_flag
	w.bit(boolBit(colourPresent)) // vui_parameters_present_flag
	if colourPresent {
		w.bit(0) // aspect_ratio_info_present_flag
		w.bit(0) // overscan_info_present_flag
		w.bit(1) // video_signal_type_present_flag
		w.bits(5, 3)
		w.bit(0)
		w.bit(1)     // colour_description_present_flag
		w.bits(1, 8) // colour_primaries
		w.bits(uint(transfer), 8)
		w.bits(1, 8) // matrix_coefficients
		w.bit(0)     // chroma_loc_info_present_flag
		w.bit(0)     // timing_info_present_flag
		w.bit(0)     // nal_hrd_parameters_present_flag
		w.bit(0)     // vcl_hrd_parameters_present_flag
		w.bit(0)     // pic_struct_present_flag
		w.bit(0)     // bitstream_restriction_flag
	}
	return w.flushRBSP()
}

// craftHEVCSPS builds a minimal HEVC SPS RBSP (max_sub_layers 0, no RPS,
// optional VUI colour description).
func craftHEVCSPS(transfer byte, colourPresent bool) []byte {
	w := &bitWriter{}
	w.bits(0, 4) // sps_video_parameter_set_id
	w.bits(0, 3) // sps_max_sub_layers_minus1
	w.bit(1)     // sps_temporal_id_nesting_flag
	// profile_tier_level(profilePresent, maxSubLayers 0)
	w.bits(0, 2)
	w.bit(0)
	w.bits(1, 5) // profile_idc
	w.bits(0x60000000, 32)
	w.bit(1)       // progressive
	w.bit(0)       // interlaced
	w.bit(0)       // non_packed
	w.bit(1)       // frame_only
	w.bits(0, 44)  // constraint flags
	w.bits(120, 8) // level_idc
	w.ue(0)        // sps_id
	w.ue(1)        // chroma_format_idc
	w.ue(39)
	w.ue(22)
	w.bit(0) // conformance_window_flag
	w.ue(0)  // bit_depth_luma_minus8
	w.ue(0)  // bit_depth_chroma_minus8
	w.ue(0)  // log2_max_pic_order_cnt_lsb_minus4
	w.bit(1) // sub_layer_ordering_info_present_flag
	w.ue(1)
	w.ue(0)
	w.ue(0)
	w.ue(0) // log2_min_luma_coding_block_size_minus3
	w.ue(0)
	w.ue(0)
	w.ue(0)
	w.ue(0)
	w.ue(0)
	w.bit(0)                      // scaling_list_enabled_flag
	w.bit(1)                      // amp_enabled_flag
	w.bit(1)                      // sao_enabled_flag
	w.bit(0)                      // pcm_enabled_flag
	w.ue(0)                       // num_short_term_ref_pic_sets
	w.bit(0)                      // long_term_ref_pics_present_flag
	w.bit(0)                      // temporal_mvp
	w.bit(1)                      // strong_intra_smoothing
	w.bit(boolBit(colourPresent)) // vui_parameters_present_flag
	if colourPresent {
		w.bit(0)
		w.bit(0)
		w.bit(1)
		w.bits(5, 3)
		w.bit(0)
		w.bit(1)
		w.bits(1, 8)
		w.bits(uint(transfer), 8)
		w.bits(1, 8)
		w.bit(0) // chroma_loc_info_present_flag
		w.bit(0) // neutral_chroma_indication_flag
		w.bit(0) // field_seq_flag
		w.bit(0) // frame_field_info_present_flag
		w.bit(0) // default_display_window_flag
		w.bit(0) // vui_timing_info_present_flag
		w.bit(0) // bitstream_restriction_flag
	}
	w.bit(0) // sps_extension_present_flag
	return w.flushRBSP()
}

func boolBit(b bool) uint {
	if b {
		return 1
	}
	return 0
}

// wrapAVCC packs SPS RBSPs into an avcC payload (NAL header re-added).
func wrapAVCC(spsUnits ...[]byte) []byte {
	out := []byte{0x01, 0x42, 0xc0, 0x1e, 0xff, byte(len(spsUnits))}
	for _, s := range spsUnits {
		unit := append([]byte{0x67}, s...)
		out = append(out, byte(len(unit)>>8), byte(len(unit)))
		out = append(out, unit...)
	}
	out = append(out, 0x01, 0x00, 0x04, 0x68, 0xce, 0x0f, 0xc8)
	return out
}

// wrapHVCC packs SPS RBSPs into a minimal hvcC payload: a 22-byte Main-profile
// header followed by one array of NAL type 33.
func wrapHVCC(spsUnits ...[]byte) []byte {
	header := []byte{
		0x01,                   // configurationVersion
		0x01,                   // profile_space 0, tier L, profile_idc 1
		0x60, 0x00, 0x00, 0x00, // general_profile_compatibility_flags
		0x90,                         // progressive_source + frame_only_constraint
		0x00, 0x00, 0x00, 0x00, 0x00, // constraint_indicator_flags (44 bits)
		0x78,       // level_idc 120
		0xf0, 0x00, // reserved + min_spatial_segmentation_idc
		0xfc,       // reserved + parallelismType
		0xfd,       // reserved + chromaFormat 1
		0xf8,       // reserved + luma bit depth 8
		0xf8,       // reserved + chroma bit depth 8
		0x00, 0x00, // avgFrameRate
		0x03, // constant 0, layers 0, nested 0, nal_size 3 (+1 = 4)
	}
	out := append([]byte(nil), header...)
	out = append(out, 0x01) // num arrays
	out = append(out, 0x21) // completeness + NAL type 33
	out = append(out, 0x00, byte(len(spsUnits)))
	for _, s := range spsUnits {
		unit := append([]byte{0x42, 0x01}, s...)
		out = append(out, byte(len(unit)>>8), byte(len(unit)))
		out = append(out, unit...)
	}
	return out
}

func TestTransferCharacteristicsSynthetic(t *testing.T) {
	// AVC with VUI transfer_characteristics = 16 (BT.601).
	avcc := wrapAVCC(craftAVCSPS(16, true))
	tc, err := TransferCharacteristics(media.CodecAVC, avcc)
	if err != nil {
		t.Fatalf("avc: %v", err)
	}
	if tc != 16 {
		t.Fatalf("avc transfer = %d, want 16", tc)
	}
	// AVC without VUI colour description => 0.
	tc, err = TransferCharacteristics(media.CodecAVC, wrapAVCC(craftAVCSPS(0, false)))
	if err != nil {
		t.Fatalf("avc novui: %v", err)
	}
	if tc != 0 {
		t.Fatalf("avc novui transfer = %d, want 0", tc)
	}
	// HEVC with VUI transfer_characteristics = 1 (BT.709).
	hvcc := wrapHVCC(craftHEVCSPS(1, true))
	tc, err = TransferCharacteristics(media.CodecHEVC, hvcc)
	if err != nil {
		t.Fatalf("hevc: %v", err)
	}
	if tc != 1 {
		t.Fatalf("hevc transfer = %d, want 1", tc)
	}
	// HEVC without VUI => 0.
	tc, err = TransferCharacteristics(media.CodecHEVC, wrapHVCC(craftHEVCSPS(0, false)))
	if err != nil {
		t.Fatalf("hevc novui: %v", err)
	}
	if tc != 0 {
		t.Fatalf("hevc novui transfer = %d, want 0", tc)
	}
	// Non-AVC/HEVC codecs never parse.
	if tc, err := TransferCharacteristics(media.CodecVP9, nil); tc != 0 || err != nil {
		t.Fatalf("vp9 = %d,%v, want 0,nil", tc, err)
	}
}

func TestTransferCharacteristicsRealBytes(t *testing.T) {
	// Neither corpus file carries VUI colour descriptions, so both yield 0
	// (verified: the SPS RBSPs parse cleanly end to end).
	tc, err := TransferCharacteristics(media.CodecAVC, mustDecodeHex(t, realAVCC))
	if err != nil {
		t.Fatalf("avc: %v", err)
	}
	if tc != 0 {
		t.Fatalf("avc transfer = %d, want 0", tc)
	}
	tc, err = TransferCharacteristics(media.CodecHEVC, mustDecodeHex(t, realHVCC))
	if err != nil {
		t.Fatalf("hevc: %v", err)
	}
	if tc != 0 {
		t.Fatalf("hevc transfer = %d, want 0", tc)
	}
}

func TestFlipBitsAndHEVCSpaceLetter(t *testing.T) {
	// profile_space 1 => 'A' prefix (codec_config.c:395-398).
	header := mustDecodeHex(t, realHVCC)[:22]
	header[1] = 0x41 // profile_space 1, tier L, profile_idc 1
	payload := append(append([]byte(nil), header...), 0x00)
	cfg, err := ParseHVCC(payload)
	if err != nil {
		t.Fatalf("ParseHVCC: %v", err)
	}
	info := videoInfo(media.CodecHEVC, 0x31637668, payload)
	if got, want := CodecName(info, cfg), "hvc1.A1.6.L63.90"; got != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}

// TestHVCCNALUnitsIsDeterministic is a regression test for a real hazard: the
// parsed NAL arrays used to live only in a Go map, and map iteration order is
// randomised per iteration. Concatenating them (Annex-B extra data, the TS
// path's inlined parameter sets) therefore produced different bytes on every
// call - which would make any byte-differential test flake and the output
// non-reproducible. The reference walks the arrays in hvcC box order
// (hevc_parser.c), and so must we.
func TestHVCCNALUnitsIsDeterministic(t *testing.T) {
	cfg, err := ParseHVCC(mustDecodeHex(t, realHVCC))
	if err != nil {
		t.Fatalf("ParseHVCC: %v", err)
	}
	if len(cfg.Order) == 0 {
		t.Fatal("ParseHVCC did not record the box order of the NAL arrays")
	}
	// Box order for this file is VPS(32), SPS(33), PPS(34) - ascending, as the
	// reference writes it.
	for i := 1; i < len(cfg.Order); i++ {
		if cfg.Order[i] <= cfg.Order[i-1] {
			t.Fatalf("array order not preserved: %v", cfg.Order)
		}
	}

	first := HVCCNALUnits(cfg)
	for i := 0; i < 64; i++ {
		if got := HVCCNALUnits(cfg); !bytes.Equal(got, first) {
			t.Fatalf("HVCCNALUnits is not deterministic on call %d:\n first=%x\n got  =%x",
				i, first[:min(len(first), 32)], got[:min(len(got), 32)])
		}
	}
	if len(first) == 0 {
		t.Fatal("empty NAL unit stream")
	}
	// Every unit must be start-code prefixed.
	if !bytes.HasPrefix(first, []byte{0x00, 0x00, 0x00, 0x01}) {
		t.Fatalf("missing Annex-B start code: %x", first[:4])
	}
}
