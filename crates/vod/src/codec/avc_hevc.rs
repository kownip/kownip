//! SPS walkers behind [`transfer_characteristics`]: the full AVC and HEVC
//! sequence-parameter-set field walks, keeping only the VUI
//! transfer_characteristics (and, for HEVC, the short-term RPS sets the walk
//! needs to stay in sync).

use super::{
    bad, emulation_prevention_decode, hvcc_order, parse_avcc, parse_hvcc, rbsp_trailing_bits,
    BitReader,
};
use crate::error::Result;
use crate::media::CodecId;

/// Holds the one parsed value [`transfer_characteristics`] needs. The full
/// sequence-parameter-set parse is ported (field order and skips match
/// avc_parser_seq_parameter_set_rbsp, vod/avc_parser.c:172-314) but only the
/// VUI transfer_characteristics is retained.
#[derive(Default)]
pub(crate) struct AvcSps {
    pub(crate) transfer_characteristics: u8,
}

fn avc_skip_scaling_list(r: &mut BitReader<'_>, size: i32) {
    let mut last: i64 = 8;
    let mut next: i64 = 8;
    for _ in 0..size {
        if next != 0 {
            let delta = r.get_se();
            next = (last + delta as i64) & 0xff;
        }
        if next == 0 {
            // last stays
        } else {
            last = next;
        }
    }
}

/// Ports avc_parser_parse_vui_parameters (vod/avc_parser.c:70-150).
fn avc_parse_vui(sps: &mut AvcSps, r: &mut BitReader<'_>) {
    if r.get_one() != 0 {
        // aspect_ratio_info_present_flag
        if r.get(8) == 255 {
            // EXTENDED_SAR, avc_hevc_parser.h:9
            r.skip(16); // sar_width
            r.skip(16); // sar_height
        }
    }
    if r.get_one() != 0 {
        // overscan_info_present_flag
        r.get_one(); // overscan_appropriate_flag
    }
    if r.get_one() != 0 {
        // video_signal_type_present_flag
        r.skip(3); // video_format
        r.get_one(); // video_full_range_flag
        if r.get_one() != 0 {
            // colour_description_present_flag
            r.skip(8); // colour_primaries
            sps.transfer_characteristics = r.get(8) as u8;
            r.skip(8); // matrix_coefficients
        }
    }
    if r.get_one() != 0 {
        // chroma_loc_info_present_flag
        r.skip_ue(); // chroma_sample_loc_type_top_field
        r.skip_ue(); // chroma_sample_loc_type_bottom_field
    }
    if r.get_one() != 0 {
        // timing_info_present_flag
        r.skip(32); // num_units_in_tick
        r.skip(32); // time_scale
        r.get_one(); // fixed_frame_rate_flag
    }
    let nal_hrd = r.get_one();
    let vcl_hrd = r.get_one();
    if nal_hrd != 0 || vcl_hrd != 0 {
        r.get_one(); // low_delay_hrd_flag
    }
    r.get_one(); // pic_struct_present_flag
    if r.get_one() != 0 {
        // bitstream_restriction_flag
        r.get_one(); // motion_vectors_over_pic_boundaries_flag
        r.skip_ue(); // max_bytes_per_pic_denom
        r.skip_ue(); // max_bits_per_mb_denom
        r.skip_ue(); // log2_max_mv_length_horizontal
        r.skip_ue(); // log2_max_mv_length_vertical
        r.skip_ue(); // num_reorder_frames
        r.skip_ue(); // max_dec_frame_buffering
    }
}

/// Ports avc_parser_skip_hrd_parameters (vod/avc_parser.c:49-67).
fn avc_skip_hrd(r: &mut BitReader<'_>) {
    let cpb_cnt = r.get_ue(); // cpb_cnt_minus1
    r.skip(4); // bit_rate_scale
    r.skip(4); // cpb_size_scale
    let mut i: u32 = 0;
    while i <= cpb_cnt && !r.eof {
        r.skip_ue(); // bit_rate_value_minus1
        r.skip_ue(); // cpb_size_value_minus1
        r.get_one(); // cbr_flag
        i = i.wrapping_add(1);
    }
    r.skip(5); // initial_cpb_removal_delay_length_minus1
    r.skip(5); // cpb_removal_delay_length_minus1
    r.skip(5); // dpb_output_delay_length_minus1
    r.skip(5); // time_offset_length
}

/// Ports avc_parser_seq_parameter_set_rbsp (vod/avc_parser.c:172-314): full
/// field walk, keeping only the transfer characteristics. NAL header byte
/// already stripped; `data` is the RBSP (emulation prevention already decoded
/// by the caller).
pub(crate) fn avc_parse_sps(data: &[u8]) -> Result<AvcSps> {
    let mut r = BitReader::new(data);
    let mut sps = AvcSps::default();
    let profile_idc = r.get(8);
    r.get_one(); // constraint_set0_flag
    r.get_one(); // constraint_set1_flag
    r.get_one(); // constraint_set2_flag
    r.skip(5); // reserved_zero_5bits
    r.skip(8); // level_idc
    if r.get_ue() >= 32 {
        // seq_parameter_set_id, MAX_SPS_COUNT
        return Err(bad("invalid AVC sps id"));
    }
    match profile_idc {
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135 => {
            let chroma_format_idc = r.get_ue();
            if chroma_format_idc == 3 {
                r.get_one(); // separate_colour_plane_flag
            }
            r.skip_ue(); // bit_depth_luma_minus8
            r.skip_ue(); // bit_depth_chroma_minus8
            r.get_one(); // qpprime_y_zero_transform_bypass_flag
            if r.get_one() != 0 {
                // seq_scaling_matrix_present_flag
                let mut limit: u32 = 8;
                if chroma_format_idc == 3 {
                    limit = 12;
                }
                for i in 0..limit {
                    if r.get_one() != 0 {
                        // seq_scaling_list_present_flag
                        if i < 6 {
                            avc_skip_scaling_list(&mut r, 16);
                        } else {
                            avc_skip_scaling_list(&mut r, 64);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    r.skip_ue(); // log2_max_frame_num_minus4
    let pic_order_cnt_type = r.get_ue();
    match pic_order_cnt_type {
        0 => {
            r.skip_ue(); // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.get_one(); // delta_pic_order_always_zero_flag
            r.skip_se(); // offset_for_non_ref_pic
            r.skip_se(); // offset_for_top_to_bottom_field
            let n = r.get_ue(); // num_ref_frames_in_pic_order_cnt_cycle
            let mut i: u32 = 0;
            while i < n && !r.eof {
                r.skip_se(); // offset_for_ref_frame[i]
                i += 1;
            }
        }
        _ => {}
    }
    r.skip_ue(); // num_ref_frames
    r.get_one(); // gaps_in_frame_num_value_allowed_flag
    r.skip_ue(); // pic_width_in_mbs_minus1
    r.skip_ue(); // pic_height_in_map_units_minus1
    if r.get_one() == 0 {
        // frame_mbs_only_flag
        r.get_one(); // mb_adaptive_frame_field_flag
    }
    r.get_one(); // direct_8x8_inference_flag
    if r.get_one() != 0 {
        // frame_cropping_flag
        r.skip_ue(); // frame_crop_left_offset
        r.skip_ue(); // frame_crop_right_offset
        r.skip_ue(); // frame_crop_top_offset
        r.skip_ue(); // frame_crop_bottom_offset
    }
    if r.get_one() != 0 {
        // vui_parameters_present_flag
        avc_parse_vui(&mut sps, &mut r);
    }
    if r.eof {
        return Err(bad("truncated AVC SPS"));
    }
    if !rbsp_trailing_bits(&mut r) {
        return Err(bad("invalid AVC SPS trailing bits"));
    }
    Ok(sps)
}

/// The short-term reference picture sets required to walk inter-predicted RPS
/// entries (port of hevc_sps_t, vod/hevc_parser.c:24-45, reduced).
#[derive(Clone, Copy, Default)]
pub(crate) struct HevcStRps {
    pub(crate) num_delta_pocs: i64,
    pub(crate) delta_poc: [i32; 32],
    pub(crate) used: [u8; 32],
}

#[derive(Default)]
pub(crate) struct HevcSps {
    pub(crate) transfer_characteristics: u8,
    pub(crate) chroma_format_idc: u32,
    pub(crate) bit_depth_luma: u32,
    pub(crate) bit_depth_chroma: u32,
    pub(crate) max_sub_layers_minus1: u32,
    pub(crate) log2_max_pic_order_cnt_lsb: u32,
    pub(crate) num_short_term_rps: u32,
    pub(crate) st_rps: Vec<HevcStRps>,
}

/// Ports hevc_parser_skip_profile_tier_level (vod/hevc_parser.c:350-409).
fn hevc_skip_profile_tier_level(
    r: &mut BitReader<'_>,
    profile_present: bool,
    max_sub_layers_minus1: u32,
) {
    if profile_present {
        r.skip(2); // general_profile_space
        r.get_one(); // general_tier_flag
        r.skip(5); // general_profile_idc
        r.skip(32); // general_profile_compatibility_flag
        r.get_one(); // general_progressive_source_flag
        r.get_one(); // general_interlaced_source_flag
        r.get_one(); // general_non_packed_constraint_flag
        r.get_one(); // general_frame_only_constraint_flag
        r.skip(43); // general_reserved_zero_43bits
        r.get_one(); // general_reserved_zero_bit
    }
    r.skip(8); // general_level_idc
    let mut sub_profile: u32 = 0;
    let mut sub_level: u32 = 0;
    let mut i: u32 = 0;
    while i < max_sub_layers_minus1 && !r.eof {
        sub_profile |= r.get_one() << i;
        sub_level |= r.get_one() << i;
        i += 1;
    }
    if max_sub_layers_minus1 > 0 {
        for _ in max_sub_layers_minus1..8 {
            r.skip(2); // reserved_zero_2bits[i]
        }
    }
    let mut i: u32 = 0;
    while i < max_sub_layers_minus1 && !r.eof {
        if (sub_profile >> i) & 1 != 0 {
            r.skip(2);
            r.get_one();
            r.skip(5);
            r.skip(32);
            r.get_one();
            r.get_one();
            r.get_one();
            r.get_one();
            r.skip(43);
            r.get_one();
        }
        if (sub_level >> i) & 1 != 0 {
            r.skip(8); // sub_layer_level_idc[i]
        }
        i += 1;
    }
}

/// Ports hevc_parser_skip_scaling_list_data (vod/hevc_parser.c:412-445).
fn hevc_skip_scaling_list_data(r: &mut BitReader<'_>) {
    for size_id in 0u32..4 {
        let inc: u32 = if size_id == 3 { 3 } else { 1 };
        let mut matrix_id: u32 = 0;
        while matrix_id < 6 {
            if r.get_one() == 0 {
                // scaling_list_pred_mode_flag
                r.skip_ue(); // scaling_list_pred_matrix_id_delta
            } else {
                let mut coef_num: u32 = 64;
                let c: i64 = 1 << (4 + (size_id << 1));
                if c < 64 {
                    coef_num = c as u32;
                }
                if size_id > 1 {
                    r.skip_se(); // scaling_list_dc_coef_minus8
                }
                let mut i: u32 = 0;
                while i < coef_num && !r.eof {
                    r.skip_se(); // scaling_list_delta_coef
                    i += 1;
                }
            }
            matrix_id += inc;
        }
    }
}

/// Ports hevc_parser_skip_st_ref_pic_set (vod/hevc_parser.c:449-607, based on
/// ffmpeg's ff_hevc_decode_short_term_rps). `rps` is a scratch value the
/// caller stores at `sps.st_rps[idx]` afterwards; the Go writes through a
/// pointer into the same slice, which Rust cannot alias, and the reference set
/// is always an earlier element so the result is identical.
fn hevc_skip_st_rps(
    r: &mut BitReader<'_>,
    sps: &HevcSps,
    idx: u32,
    rps: &mut HevcStRps,
) -> Result<()> {
    let mut inter_pred = false;
    if idx != 0 {
        inter_pred = r.get_one() != 0;
    }
    if inter_pred {
        let mut delta_idx: u32 = 1;
        if idx == sps.num_short_term_rps {
            delta_idx = r.get_ue().wrapping_add(1);
            if delta_idx > idx {
                return Err(bad("invalid HEVC delta_idx"));
            }
        }
        let rf = &sps.st_rps[idx.wrapping_sub(delta_idx) as usize];
        let delta_sign = r.get_one();
        let abs_delta = r.get_ue().wrapping_add(1);
        if !(1..=32768).contains(&abs_delta) {
            return Err(bad(format!("invalid HEVC abs_delta_rps {abs_delta}")));
        }
        let mut delta_rps = abs_delta as i32;
        if delta_sign != 0 {
            delta_rps = -delta_rps;
        }
        let mut num_neg: i64 = 0;
        let mut k: usize = 0;
        let mut i: usize = 0;
        while i <= rf.delta_poc.len() && !r.eof {
            let used = r.get_one();
            rps.used[k] = used as u8;
            let mut use_delta: u32 = 1;
            if used == 0 {
                use_delta = r.get_one();
            }
            if used != 0 || use_delta != 0 {
                let delta_poc: i32 = if i < rf.delta_poc.len() {
                    delta_rps.wrapping_add(rf.delta_poc[i])
                } else {
                    delta_rps
                };
                rps.delta_poc[k] = delta_poc;
                if delta_poc < 0 {
                    num_neg += 1;
                }
                k += 1;
            }
            if i == rf.delta_poc.len() {
                break;
            }
            i += 1;
        }
        rps.num_delta_pocs = k as i64;
        // sort increasing (C insertion pass, hevc_parser.c:543-557)
        let mut i: i64 = 1;
        while i < rps.num_delta_pocs {
            let delta_poc = rps.delta_poc[i as usize];
            let used = rps.used[i as usize];
            let mut k: i64 = i - 1;
            while k >= 0 {
                let ku = k as usize;
                let tmp = rps.delta_poc[ku];
                if delta_poc < tmp {
                    rps.delta_poc[ku + 1] = tmp;
                    rps.used[ku + 1] = rps.used[ku];
                    rps.delta_poc[ku] = delta_poc;
                    rps.used[ku] = used;
                }
                k -= 1;
            }
            i += 1;
        }
        // flip negatives to largest-first (hevc_parser.c:560-570)
        let mut i: i64 = 0;
        let mut k: i64 = num_neg - 1;
        while i < num_neg >> 1 {
            rps.delta_poc.swap(i as usize, k as usize);
            rps.used.swap(i as usize, k as usize);
            i += 1;
            k -= 1;
        }
    } else {
        let num_neg = r.get_ue();
        let num_pos = r.get_ue();
        if num_neg >= 16 || num_pos >= 16 {
            // HEVC_MAX_REFS
            return Err(bad("too many HEVC refs"));
        }
        rps.num_delta_pocs = num_neg.wrapping_add(num_pos) as i64;
        let mut prev: i32 = 0;
        let mut i: i64 = 0;
        while (i as u32) < num_neg && !r.eof {
            prev = prev.wrapping_sub(r.get_ue().wrapping_add(1) as i32); // delta_poc_s0_minus1[i]
            rps.delta_poc[i as usize] = prev;
            rps.used[i as usize] = r.get_one() as u8;
            i += 1;
        }
        prev = 0;
        while i < rps.num_delta_pocs && !r.eof {
            prev = prev.wrapping_add(r.get_ue().wrapping_add(1) as i32); // delta_poc_s1_minus1[i]
            rps.delta_poc[i as usize] = prev;
            rps.used[i as usize] = r.get_one() as u8;
            i += 1;
        }
    }
    Ok(())
}

/// Ports hevc_parser_skip_vui_parameters (vod/hevc_parser.c:169-258), keeping
/// the transfer characteristics.
fn hevc_parse_vui(r: &mut BitReader<'_>, sps: &mut HevcSps) {
    if r.get_one() != 0 {
        // aspect_ratio_info_present_flag
        if r.get(8) == 255 {
            // EXTENDED_SAR
            r.skip(16); // sar_width
            r.skip(16); // sar_height
        }
    }
    if r.get_one() != 0 {
        // overscan_info_present_flag
        r.get_one(); // overscan_appropriate_flag
    }
    if r.get_one() != 0 {
        // video_signal_type_present_flag
        r.skip(3); // video_format
        r.get_one(); // video_full_range_flag
        if r.get_one() != 0 {
            // colour_description_present_flag
            r.skip(8); // colour_primaries
            sps.transfer_characteristics = r.get(8) as u8;
            r.skip(8); // matrix_coeffs
        }
    }
    if r.get_one() != 0 {
        // chroma_loc_info_present_flag
        r.skip_ue();
        r.skip_ue();
    }
    r.get_one(); // neutral_chroma_indication_flag
    r.get_one(); // field_seq_flag
    r.get_one(); // frame_field_info_present_flag
    if r.get_one() != 0 {
        // default_display_window_flag
        r.skip_ue();
        r.skip_ue();
        r.skip_ue();
        r.skip_ue();
    }
    if r.get_one() != 0 {
        // vui_timing_info_present_flag
        r.skip(32); // vui_num_units_in_tick
        r.skip(32); // vui_time_scale
        if r.get_one() != 0 {
            // vui_poc_proportional_to_timing_flag
            r.skip_ue(); // vui_num_ticks_poc_diff_one_minus1
        }
        if r.get_one() != 0 {
            // vui_hrd_parameters_present_flag
            hevc_skip_hrd(r, true, sps.max_sub_layers_minus1);
        }
    }
    if r.get_one() != 0 {
        // bitstream_restriction_flag
        r.get_one(); // tiles_fixed_structure_flag
        r.get_one(); // motion_vectors_over_pic_boundaries_flag
        r.get_one(); // restricted_ref_pic_lists_flag
        r.skip_ue(); // min_spatial_segmentation_idc
        r.skip_ue(); // max_bytes_per_pic_denom
        r.skip_ue(); // max_bits_per_min_cu_denom
        r.skip_ue(); // log2_max_mv_length_horizontal
        r.skip_ue(); // log2_max_mv_length_vertical
    }
}

/// Ports hevc_parser_hrd_parameters (vod/hevc_parser.c:93-166).
fn hevc_skip_hrd(r: &mut BitReader<'_>, common_inf: bool, max_sub_layers_minus1: u32) {
    let mut nal_hrd: u32 = 0;
    let mut vcl_hrd: u32 = 0;
    let mut sub_pic_hrd: u32 = 0;
    let mut cpb_cnt_minus1: u32 = 0;
    if common_inf {
        nal_hrd = r.get_one();
        vcl_hrd = r.get_one();
        if nal_hrd != 0 || vcl_hrd != 0 {
            sub_pic_hrd = r.get_one();
            if sub_pic_hrd != 0 {
                r.skip(8); // tick_divisor_minus2
                r.skip(5); // du_cpb_removal_delay_increment_length_minus1
                r.get_one(); // sub_pic_cpb_params_in_pic_timing_sei_flag
                r.skip(5); // dpb_output_delay_du_length_minus1
            }
            r.skip(4); // bit_rate_scale
            r.skip(4); // cpb_size_scale
            if sub_pic_hrd != 0 {
                r.skip(4); // cpb_size_du_scale
            }
            r.skip(5); // initial_cpb_removal_delay_length_minus1
            r.skip(5); // au_cpb_removal_delay_length_minus1
            r.skip(5); // dpb_output_delay_length_minus1
        }
    }
    let mut i: u32 = 0;
    while i <= max_sub_layers_minus1 && !r.eof {
        let fixed_general = r.get_one();
        let mut fixed_within: u32 = 1;
        if fixed_general == 0 {
            fixed_within = r.get_one();
        }
        let mut low_delay: u32 = 0;
        if fixed_within != 0 {
            r.skip_ue(); // elemental_duration_in_tc_minus1[i]
        } else {
            low_delay = r.get_one();
        }
        if low_delay == 0 {
            cpb_cnt_minus1 = r.get_ue();
        }
        if nal_hrd != 0 {
            hevc_skip_sub_layer_hrd(r, cpb_cnt_minus1, sub_pic_hrd);
        }
        if vcl_hrd != 0 {
            hevc_skip_sub_layer_hrd(r, cpb_cnt_minus1, sub_pic_hrd);
        }
        i += 1;
    }
}

/// Ports hevc_parser_sub_layer_hrd_parameters (vod/hevc_parser.c:72-90).
fn hevc_skip_sub_layer_hrd(r: &mut BitReader<'_>, cpb_cnt_minus1: u32, sub_pic_hrd: u32) {
    let mut i: u32 = 0;
    while i <= cpb_cnt_minus1 && !r.eof {
        r.skip_ue(); // bit_rate_value_minus1[i]
        r.skip_ue(); // cpb_size_value_minus1[i]
        if sub_pic_hrd != 0 {
            r.skip_ue(); // cpb_size_du_value_minus1[i]
            r.skip_ue(); // bit_rate_du_value_minus1[i]
        }
        r.get_one(); // cbr_flag[i]
        i = i.wrapping_add(1);
    }
}

/// Ports hevc_parser_skip_sps_range_extension; callers need only the bit
/// consumption; the body is inlined from the range extension skip
/// (vod/hevc_parser.c:261-273).
fn hevc_skip_sps_range_extension(r: &mut BitReader<'_>) {
    r.get_one(); // transform_skip_rotation_enabled_flag
    r.get_one(); // transform_skip_context_enabled_flag
    r.get_one(); // implicit_rdpcm_enabled_flag
    r.get_one(); // explicit_rdpcm_enabled_flag
    r.get_one(); // extended_precision_processing_flag
    r.get_one(); // intra_smoothing_disabled_flag
    r.get_one(); // high_precision_offsets_enabled_flag
    r.get_one(); // persistent_rice_adaptation_enabled_flag
    r.get_one(); // cabac_bypass_alignment_enabled_flag
}

/// Ports hevc_parser_skip_sps_multilayer_extension
/// (vod/hevc_parser.c:312-316, Annex F).
fn hevc_skip_sps_multilayer_extension(r: &mut BitReader<'_>) {
    r.get_one(); // inter_view_mv_vert_constraint_flag
}

/// Ports hevc_parser_skip_sps_3d_extension (vod/hevc_parser.c:319-347, Annex I).
fn hevc_skip_sps_3d_extension(r: &mut BitReader<'_>) {
    for d in 0..=1 {
        r.get_one(); // iv_di_mc_enabled_flag[d]
        r.get_one(); // iv_mv_scal_enabled_flag[d]
        if d == 0 {
            r.skip_ue(); // log2_ivmc_sub_pb_size_minus3[d]
            r.get_one(); // iv_res_pred_enabled_flag[d]
            r.get_one(); // depth_ref_enabled_flag[d]
            r.get_one(); // vsp_mc_enabled_flag[d]
            r.get_one(); // dbbp_enabled_flag[d]
        } else {
            r.get_one(); // tex_mc_enabled_flag[d]
            r.skip_ue(); // log2_texmc_sub_pb_size_minus3[d]
            r.get_one(); // intra_contour_enabled_flag[d]
            r.get_one(); // intra_dc_only_wedge_enabled_flag[d]
            r.get_one(); // cqt_cu_part_pred_enabled_flag[d]
            r.get_one(); // inter_dc_only_enabled_flag[d]
            r.get_one(); // skip_intra_enabled_flag[d]
        }
    }
}

/// Ports avc_hevc_parser_ceil_log2 (vod/avc_hevc_parser.c:158).
pub(crate) fn ceil_log2(mut val: u32) -> u32 {
    let mut result: u32 = 0;
    val = val.wrapping_sub(1);
    while val != 0 {
        val >>= 1;
        result += 1;
    }
    result
}

/// Ports hevc_parser_parse_sps_scc_extension (vod/hevc_parser.c:276-309).
fn hevc_skip_sps_scc_extension(r: &mut BitReader<'_>, sps: &HevcSps) {
    r.get_one(); // sps_curr_pic_ref_enabled_flag
    if r.get_one() != 0 {
        // palette_mode_enabled_flag
        r.skip_ue(); // palette_max_size
        r.skip_ue(); // delta_palette_max_predictor_size
        if r.get_one() != 0 {
            // sps_palette_predictor_initializer_present_flag
            let num_init = r.get_ue() as i64;
            let mut num_comps = 3;
            if sps.chroma_format_idc == 0 {
                num_comps = 1;
            }
            for comp in 0..num_comps {
                let mut depth = sps.bit_depth_luma;
                if comp != 0 {
                    depth = sps.bit_depth_chroma;
                }
                let mut i: i64 = 0;
                while i <= num_init && !r.eof {
                    r.skip(depth as i64);
                    i += 1;
                }
            }
        }
    }
    let _ = r.get(2); // motion_vector_resolution_control_idc
    r.get_one(); // intra_boundary_filtering_disabled_flag
}

/// Ports hevc_parser_seq_parameter_set_rbsp (vod/hevc_parser.c:610-802): full
/// field walk, keeping the transfer characteristics and the short-term RPS
/// sets. The 2-byte NAL header is already stripped; `data` is the RBSP.
pub(crate) fn hevc_parse_sps(data: &[u8]) -> Result<HevcSps> {
    let mut r = BitReader::new(data);
    let mut sps = HevcSps::default();
    r.skip(4); // sps_video_parameter_set_id
    sps.max_sub_layers_minus1 = r.get(3);
    r.get_one(); // sps_temporal_id_nesting_flag
    hevc_skip_profile_tier_level(&mut r, true, sps.max_sub_layers_minus1);
    let id = r.get_ue(); // sps_seq_parameter_set_id, MAX_SPS_COUNT
    if id >= 32 {
        return Err(bad(format!("invalid HEVC sps id {id}")));
    }
    sps.chroma_format_idc = r.get_ue();
    if sps.chroma_format_idc == 3 {
        r.get_one(); // separate_colour_plane_flag
    }
    r.skip_ue(); // pic_width_in_luma_samples
    r.skip_ue(); // pic_height_in_luma_samples
    if r.get_one() != 0 {
        // conformance_window_flag
        r.skip_ue();
        r.skip_ue();
        r.skip_ue();
        r.skip_ue();
    }
    sps.bit_depth_luma = r.get_ue().wrapping_add(8);
    sps.bit_depth_chroma = r.get_ue().wrapping_add(8);
    sps.log2_max_pic_order_cnt_lsb = r.get_ue().wrapping_add(4);
    let sub_layer_ordering_info = r.get_one();
    let mut start: u32 = 0;
    if !sub_layer_ordering_info_flag(sub_layer_ordering_info) {
        start = sps.max_sub_layers_minus1;
    }
    let mut i = start;
    while i <= sps.max_sub_layers_minus1 && !r.eof {
        r.skip_ue(); // sps_max_dec_pic_buffering_minus1[i]
        r.skip_ue(); // sps_max_num_reorder_pics[i]
        r.skip_ue(); // sps_max_latency_increase_plus1[i]
        i += 1;
    }
    r.skip_ue(); // log2_min_luma_coding_block_size_minus3
    r.skip_ue(); // log2_diff_max_min_luma_coding_block_size
    r.skip_ue(); // log2_min_luma_transform_block_size_minus2
    r.skip_ue(); // log2_diff_max_min_luma_transform_block_size
    r.skip_ue(); // max_transform_hierarchy_depth_inter
    r.skip_ue(); // max_transform_hierarchy_depth_intra
    if r.get_one() != 0 {
        // scaling_list_enabled_flag
        if r.get_one() != 0 {
            // sps_scaling_list_data_present_flag
            hevc_skip_scaling_list_data(&mut r);
        }
    }
    r.get_one(); // amp_enabled_flag
    r.get_one(); // sample_adaptive_offset_enabled_flag
    if r.get_one() != 0 {
        // pcm_enabled_flag
        r.skip(4); // pcm_sample_bit_depth_luma_minus1
        r.skip(4); // pcm_sample_bit_depth_chroma_minus1
        r.skip_ue(); // log2_min_pcm_luma_coding_block_size_minus3
        r.skip_ue(); // log2_diff_max_min_pcm_luma_coding_block_size
        r.get_one(); // pcm_loop_filter_disabled_flag
    }
    sps.num_short_term_rps = r.get_ue();
    if sps.num_short_term_rps > 64 {
        // HEVC_MAX_SHORT_TERM_RPS_COUNT
        return Err(bad(format!(
            "invalid num_short_term_ref_pic_sets {}",
            sps.num_short_term_rps
        )));
    }
    sps.st_rps = vec![HevcStRps::default(); sps.num_short_term_rps as usize];
    let mut i: u32 = 0;
    while i < sps.num_short_term_rps && !r.eof {
        let mut cur = HevcStRps::default();
        hevc_skip_st_rps(&mut r, &sps, i, &mut cur)?;
        sps.st_rps[i as usize] = cur;
        i += 1;
    }
    if r.get_one() != 0 {
        // long_term_ref_pics_present_flag
        let num_ltrps = r.get_ue();
        if num_ltrps > 32 {
            // HEVC_MAX_LONG_TERM_RPS_COUNT
            return Err(bad(format!(
                "invalid num_long_term_ref_pics_sps {num_ltrps}"
            )));
        }
        let mut i: u32 = 0;
        while i < num_ltrps && !r.eof {
            r.skip(sps.log2_max_pic_order_cnt_lsb as i64); // lt_ref_pic_poc_lsb_sps[i]
            r.get_one(); // used_by_curr_pic_lt_sps_flag[i]
            i += 1;
        }
    }
    r.get_one(); // sps_temporal_mvp_enabled_flag
    r.get_one(); // strong_intra_smoothing_enabled_flag
    if r.get_one() != 0 {
        // vui_parameters_present_flag
        hevc_parse_vui(&mut r, &mut sps);
    }
    if r.get_one() != 0 {
        // sps_extension_present_flag
        let range_ext = r.get_one();
        let multilayer_ext = r.get_one();
        let d3_ext = r.get_one();
        let scc_ext = r.get_one();
        let ext4bits = r.get(4);
        if range_ext != 0 {
            hevc_skip_sps_range_extension(&mut r);
        }
        if multilayer_ext != 0 {
            hevc_skip_sps_multilayer_extension(&mut r);
        }
        if d3_ext != 0 {
            hevc_skip_sps_3d_extension(&mut r);
        }
        if scc_ext != 0 {
            hevc_skip_sps_scc_extension(&mut r, &sps);
        }
        if ext4bits != 0 {
            if r.eof {
                return Err(bad("truncated HEVC SPS extension"));
            }
            return Ok(sps);
        }
    }
    if r.eof {
        return Err(bad("truncated HEVC SPS"));
    }
    if !rbsp_trailing_bits(&mut r) {
        return Err(bad("invalid HEVC SPS trailing bits"));
    }
    Ok(sps)
}

fn sub_layer_ordering_info_flag(v: u32) -> bool {
    v != 0
}

/// Extracts the SPS/VPS transfer characteristics byte
/// (avc_parser_get_transfer_characteristics, vod/avc_parser.c:1024, and the
/// HEVC equivalent, vod/hevc_parser.c:1938): the first non-zero VUI
/// transfer_characteristics across the SPS NALs in the decoder config,
/// defaulting to 0 when no VUI colour description is present.
///
/// `extra_data` is the raw avcC/hvcC box payload. Only AVC and HEVC need it —
/// this mirrors media_format_finalize_track, which only parses transfer
/// characteristics for those two codecs and only when
/// PARSE_FLAG_CODEC_TRANSFER_CHAR is set (vod/media_format.c:23-33).
///
/// Deviation: PPS NALs are not validated. The C parses them too
/// (avc_parser_parse_extra_data walks both arrays), but a PPS carries no VUI
/// and cannot change the result; skipping its validation keeps this a pure
/// SPS-attribute reader.
pub fn transfer_characteristics(codec: CodecId, extra_data: &[u8]) -> Result<u8> {
    match codec {
        CodecId::AVC => {
            let cfg = parse_avcc(extra_data)?;
            for unit in &cfg.sps {
                if unit.is_empty() {
                    continue;
                }
                if unit[0] & 0x1f != 7 {
                    // AVC_NAL_SPS, vod/avc_defs.h:12
                    continue;
                }
                let sps = avc_parse_sps(&emulation_prevention_decode(&unit[1..]))?;
                if sps.transfer_characteristics != 0 {
                    return Ok(sps.transfer_characteristics);
                }
            }
            Ok(0)
        }
        CodecId::HEVC => {
            let cfg = parse_hvcc(extra_data)?;
            for nal_type in hvcc_order(&cfg) {
                if nal_type != 33 {
                    // HEVC_NAL_SPS_NUT, vod/avc_defs.h:42
                    continue;
                }
                if let Some(units) = cfg.arrays.get(&nal_type) {
                    for unit in units {
                        if unit.len() < 2 {
                            // HEVC_NAL_HEADER_SIZE
                            continue;
                        }
                        let sps = hevc_parse_sps(&emulation_prevention_decode(&unit[2..]))?;
                        if sps.transfer_characteristics != 0 {
                            return Ok(sps.transfer_characteristics);
                        }
                    }
                }
            }
            Ok(0)
        }
        _ => Ok(0),
    }
}
