use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;
use std::time::Duration;

use crate::file::ProgressCallback;
use crate::{SdkError, SdkResult};
use tokio_util::sync::CancellationToken;

const AVMEDIA_TYPE_VIDEO: c_int = 0;
const AVMEDIA_TYPE_AUDIO: c_int = 1;
const AVMEDIA_TYPE_SUBTITLE: c_int = 3;
const AVFMT_NOFILE: c_int = 0x0001;
const AVFMT_GLOBALHEADER: c_int = 0x0040;
const AVIO_FLAG_WRITE: c_int = 2;
const AVSEEK_FLAG_BACKWARD: c_int = 1;
const AV_TIME_BASE: i64 = 1_000_000;
const AV_CODEC_FLAG_GLOBAL_HEADER: c_int = 1 << 22;
const AV_PIX_FMT_YUV420P: c_int = 0;
const AV_PIX_FMT_RGBA: c_int = 26;
const AV_SAMPLE_FMT_S16: c_int = 1;
const AV_SAMPLE_FMT_FLTP: c_int = 8;
const AVERROR_EOF: c_int = -541_478_725;
const SWS_BILINEAR: c_int = 2;
const DEFAULT_WEBM_FRAME_DURATION_MS: u32 = 33;
const MAX_WEBM_FRAME_SEQUENCE_FRAMES: usize = 120;
const AV_CODEC_ID_VP8: c_int = 139;
const AV_CODEC_ID_VP9: c_int = 167;
const AV_CODEC_ID_H264: c_int = 27;
const AV_CODEC_ID_AAC: c_int = 86018;
const AV_PKT_DATA_DISPLAYMATRIX: c_int = 5;
static VIDEO_ENCODER_LOCK: Mutex<()> = Mutex::new(());

#[cfg(any(target_os = "macos", target_os = "ios"))]
const AVERROR_EAGAIN: c_int = -35;
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
const AVERROR_EAGAIN: c_int = -11;

#[repr(C)]
struct AVFormatContext {
    av_class: *const c_void,
    iformat: *const AVInputFormat,
    oformat: *const AVOutputFormat,
    priv_data: *mut c_void,
    pb: *mut AVIOContext,
    ctx_flags: c_int,
    nb_streams: c_uint,
    streams: *mut *mut AVStream,
}

#[repr(C)]
struct AVInputFormat {
    _private: [u8; 0],
}

#[repr(C)]
struct AVOutputFormat {
    name: *const c_char,
    long_name: *const c_char,
    mime_type: *const c_char,
    extensions: *const c_char,
    audio_codec: c_int,
    video_codec: c_int,
    subtitle_codec: c_int,
    flags: c_int,
}

#[repr(C)]
struct AVIOContext {
    _private: [u8; 0],
}

#[repr(C)]
struct AVDictionary {
    _private: [u8; 0],
}

#[repr(C)]
struct AVDictionaryEntry {
    key: *mut c_char,
    value: *mut c_char,
}

#[repr(C)]
struct AVCodec {
    _private: [u8; 0],
}

#[repr(C)]
struct AVCodecContext {
    av_class: *const c_void,
    log_level_offset: c_int,
    codec_type: c_int,
    codec: *const AVCodec,
    codec_id: c_int,
    codec_tag: c_uint,
    priv_data: *mut c_void,
    internal: *mut c_void,
    opaque: *mut c_void,
    bit_rate: i64,
    bit_rate_tolerance: c_int,
    global_quality: c_int,
    compression_level: c_int,
    flags: c_int,
    flags2: c_int,
    extradata: *mut u8,
    extradata_size: c_int,
    time_base: AVRational,
    ticks_per_frame: c_int,
    delay: c_int,
    width: c_int,
    height: c_int,
    coded_width: c_int,
    coded_height: c_int,
    gop_size: c_int,
    pix_fmt: c_int,
    draw_horiz_band: *mut c_void,
    get_format: *mut c_void,
    max_b_frames: c_int,
    b_quant_factor: f32,
    b_quant_offset: f32,
    has_b_frames: c_int,
    i_quant_factor: f32,
    i_quant_offset: f32,
    lumi_masking: f32,
    temporal_cplx_masking: f32,
    spatial_cplx_masking: f32,
    p_masking: f32,
    dark_masking: f32,
    slice_count: c_int,
    slice_offset: *mut c_int,
    sample_aspect_ratio: AVRational,
    me_cmp: c_int,
    me_sub_cmp: c_int,
    mb_cmp: c_int,
    ildct_cmp: c_int,
    dia_size: c_int,
    last_predictor_count: c_int,
    me_pre_cmp: c_int,
    pre_dia_size: c_int,
    me_subpel_quality: c_int,
    me_range: c_int,
    slice_flags: c_int,
    mb_decision: c_int,
    intra_matrix: *mut u16,
    inter_matrix: *mut u16,
    intra_dc_precision: c_int,
    skip_top: c_int,
    skip_bottom: c_int,
    mb_lmin: c_int,
    mb_lmax: c_int,
    bidir_refine: c_int,
    keyint_min: c_int,
    refs: c_int,
    mv0_threshold: c_int,
    color_primaries: c_int,
    color_trc: c_int,
    colorspace: c_int,
    color_range: c_int,
    chroma_sample_location: c_int,
    slices: c_int,
    field_order: c_int,
    sample_rate: c_int,
    channels: c_int,
    sample_fmt: c_int,
    frame_size: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AVChannelLayout {
    order: c_int,
    nb_channels: c_int,
    u: AVChannelLayoutUnion,
    opaque: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
union AVChannelLayoutUnion {
    mask: u64,
    map: *mut c_void,
}

#[repr(C)]
struct SwsContext {
    _private: [u8; 0],
}

#[repr(C)]
struct SwrContext {
    _private: [u8; 0],
}

#[repr(C)]
struct AVAudioFifo {
    _private: [u8; 0],
}

#[repr(C)]
struct AVBufferRef {
    _private: [u8; 0],
}

#[derive(Clone, Copy)]
#[repr(C)]
struct AVRational {
    num: c_int,
    den: c_int,
}

#[repr(C)]
struct AVPacketSideData {
    data: *mut u8,
    size: usize,
    side_data_type: c_int,
}

#[repr(C)]
struct AVPacket {
    buf: *mut AVBufferRef,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
    stream_index: c_int,
    flags: c_int,
    side_data: *mut AVPacketSideData,
    side_data_elems: c_int,
    duration: i64,
    pos: i64,
    opaque: *mut c_void,
    opaque_ref: *mut AVBufferRef,
    time_base: AVRational,
}

#[repr(C)]
struct AVFrame {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
    key_frame: c_int,
    pict_type: c_int,
    sample_aspect_ratio: AVRational,
    pts: i64,
    pkt_dts: i64,
    time_base: AVRational,
    coded_picture_number: c_int,
    display_picture_number: c_int,
    quality: c_int,
    opaque: *mut c_void,
    repeat_pict: c_int,
    interlaced_frame: c_int,
    top_field_first: c_int,
    palette_has_changed: c_int,
    reordered_opaque: i64,
    sample_rate: c_int,
    channel_layout: u64,
    buf: [*mut AVBufferRef; 8],
    extended_buf: *mut *mut AVBufferRef,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
    color_primaries: c_int,
    color_trc: c_int,
    colorspace: c_int,
    chroma_location: c_int,
    best_effort_timestamp: i64,
    pkt_pos: i64,
    pkt_duration: i64,
    metadata: *mut AVDictionary,
    decode_error_flags: c_int,
    channels: c_int,
    pkt_size: c_int,
    hw_frames_ctx: *mut AVBufferRef,
    opaque_ref: *mut AVBufferRef,
    crop_top: usize,
    crop_bottom: usize,
    crop_left: usize,
    crop_right: usize,
    private_ref: *mut AVBufferRef,
    ch_layout: AVChannelLayout,
}

#[repr(C)]
struct AVStream {
    index: c_int,
    id: c_int,
    priv_data: *mut c_void,
    time_base: AVRational,
    start_time: i64,
    duration: i64,
    nb_frames: i64,
    disposition: c_int,
    discard: c_int,
    sample_aspect_ratio: AVRational,
    metadata: *mut AVDictionary,
    avg_frame_rate: AVRational,
    attached_pic: AVPacket,
    side_data: *mut AVPacketSideData,
    nb_side_data: c_int,
    event_flags: c_int,
    r_frame_rate: AVRational,
    codecpar: *mut AVCodecParameters,
}

#[repr(C)]
struct AVCodecParameters {
    codec_type: c_int,
    codec_id: c_int,
    codec_tag: c_uint,
    extradata: *mut u8,
    extradata_size: c_int,
    format: c_int,
    bit_rate: i64,
    bits_per_coded_sample: c_int,
    bits_per_raw_sample: c_int,
    profile: c_int,
    level: c_int,
    width: c_int,
    height: c_int,
    sample_aspect_ratio: AVRational,
    field_order: c_int,
    color_range: c_int,
    color_primaries: c_int,
    color_trc: c_int,
    color_space: c_int,
    chroma_location: c_int,
    video_delay: c_int,
    channel_layout: u64,
    channels: c_int,
    sample_rate: c_int,
    block_align: c_int,
    frame_size: c_int,
    initial_padding: c_int,
    trailing_padding: c_int,
    seek_preroll: c_int,
    ch_layout: AVChannelLayout,
}

unsafe extern "C" {
    fn avcodec_configuration() -> *const c_char;
    fn avcodec_license() -> *const c_char;
    fn avcodec_find_decoder(id: c_int) -> *const AVCodec;
    fn avcodec_find_decoder_by_name(name: *const c_char) -> *const AVCodec;
    fn avcodec_find_encoder(id: c_int) -> *const AVCodec;
    fn avcodec_find_encoder_by_name(name: *const c_char) -> *const AVCodec;
    fn avcodec_get_name(id: c_int) -> *const c_char;
    fn av_dict_get(
        m: *const AVDictionary,
        key: *const c_char,
        previous: *const AVDictionaryEntry,
        flags: c_int,
    ) -> *mut AVDictionaryEntry;
    fn av_dict_set(
        pm: *mut *mut AVDictionary,
        key: *const c_char,
        value: *const c_char,
        flags: c_int,
    ) -> c_int;
    fn av_dict_free(m: *mut *mut AVDictionary);
    fn av_opt_set_chlayout(
        obj: *mut c_void,
        name: *const c_char,
        layout: *const AVChannelLayout,
        search_flags: c_int,
    ) -> c_int;
    fn avformat_configuration() -> *const c_char;
    fn avutil_configuration() -> *const c_char;
    fn av_display_rotation_get(matrix: *const i32) -> f64;

    fn avformat_open_input(
        ps: *mut *mut AVFormatContext,
        url: *const c_char,
        fmt: *const AVInputFormat,
        options: *mut *mut AVDictionary,
    ) -> c_int;
    fn avformat_find_stream_info(
        ic: *mut AVFormatContext,
        options: *mut *mut AVDictionary,
    ) -> c_int;
    fn av_seek_frame(
        s: *mut AVFormatContext,
        stream_index: c_int,
        timestamp: i64,
        flags: c_int,
    ) -> c_int;
    fn av_find_best_stream(
        ic: *mut AVFormatContext,
        media_type: c_int,
        wanted_stream_nb: c_int,
        related_stream: c_int,
        decoder_ret: *mut *const AVCodec,
        flags: c_int,
    ) -> c_int;
    fn av_read_frame(s: *mut AVFormatContext, pkt: *mut AVPacket) -> c_int;
    fn avformat_close_input(s: *mut *mut AVFormatContext);
    fn avformat_alloc_output_context2(
        ctx: *mut *mut AVFormatContext,
        oformat: *const AVOutputFormat,
        format_name: *const c_char,
        filename: *const c_char,
    ) -> c_int;
    fn avformat_new_stream(s: *mut AVFormatContext, c: *const AVCodec) -> *mut AVStream;
    fn avformat_free_context(s: *mut AVFormatContext);
    fn avformat_write_header(s: *mut AVFormatContext, options: *mut *mut AVDictionary) -> c_int;
    fn av_interleaved_write_frame(s: *mut AVFormatContext, pkt: *mut AVPacket) -> c_int;
    fn av_write_trailer(s: *mut AVFormatContext) -> c_int;
    fn avio_open(s: *mut *mut AVIOContext, url: *const c_char, flags: c_int) -> c_int;
    fn avio_closep(s: *mut *mut AVIOContext) -> c_int;

    fn avcodec_alloc_context3(codec: *const AVCodec) -> *mut AVCodecContext;
    fn avcodec_parameters_copy(dst: *mut AVCodecParameters, src: *const AVCodecParameters)
        -> c_int;
    fn avcodec_parameters_from_context(
        par: *mut AVCodecParameters,
        codec: *const AVCodecContext,
    ) -> c_int;
    fn avcodec_parameters_to_context(
        codec: *mut AVCodecContext,
        par: *const AVCodecParameters,
    ) -> c_int;
    fn avcodec_open2(
        avctx: *mut AVCodecContext,
        codec: *const AVCodec,
        options: *mut *mut AVDictionary,
    ) -> c_int;
    fn avcodec_free_context(avctx: *mut *mut AVCodecContext);
    fn avcodec_send_packet(avctx: *mut AVCodecContext, avpkt: *const AVPacket) -> c_int;
    fn avcodec_receive_frame(avctx: *mut AVCodecContext, frame: *mut AVFrame) -> c_int;
    fn avcodec_send_frame(avctx: *mut AVCodecContext, frame: *const AVFrame) -> c_int;
    fn avcodec_receive_packet(avctx: *mut AVCodecContext, avpkt: *mut AVPacket) -> c_int;

    fn av_packet_alloc() -> *mut AVPacket;
    fn av_packet_rescale_ts(pkt: *mut AVPacket, tb_src: AVRational, tb_dst: AVRational);
    fn av_packet_unref(pkt: *mut AVPacket);
    fn av_packet_free(pkt: *mut *mut AVPacket);

    fn av_frame_alloc() -> *mut AVFrame;
    fn av_frame_get_buffer(frame: *mut AVFrame, align: c_int) -> c_int;
    fn av_frame_make_writable(frame: *mut AVFrame) -> c_int;
    fn av_frame_unref(frame: *mut AVFrame);
    fn av_frame_free(frame: *mut *mut AVFrame);
    fn av_channel_layout_copy(dst: *mut AVChannelLayout, src: *const AVChannelLayout) -> c_int;
    fn av_channel_layout_default(ch_layout: *mut AVChannelLayout, nb_channels: c_int);
    fn av_channel_layout_uninit(channel_layout: *mut AVChannelLayout);
    fn av_samples_alloc_array_and_samples(
        audio_data: *mut *mut *mut u8,
        linesize: *mut c_int,
        nb_channels: c_int,
        nb_samples: c_int,
        sample_fmt: c_int,
        align: c_int,
    ) -> c_int;
    fn av_freep(ptr: *mut c_void);
    fn av_audio_fifo_alloc(
        sample_fmt: c_int,
        channels: c_int,
        nb_samples: c_int,
    ) -> *mut AVAudioFifo;
    fn av_audio_fifo_free(af: *mut AVAudioFifo);
    fn av_audio_fifo_write(
        af: *mut AVAudioFifo,
        data: *mut *mut c_void,
        nb_samples: c_int,
    ) -> c_int;
    fn av_audio_fifo_read(af: *mut AVAudioFifo, data: *mut *mut c_void, nb_samples: c_int)
        -> c_int;
    fn av_audio_fifo_size(af: *mut AVAudioFifo) -> c_int;

    fn sws_getContext(
        srcW: c_int,
        srcH: c_int,
        srcFormat: c_int,
        dstW: c_int,
        dstH: c_int,
        dstFormat: c_int,
        flags: c_int,
        srcFilter: *mut c_void,
        dstFilter: *mut c_void,
        param: *const f64,
    ) -> *mut SwsContext;
    fn sws_scale(
        c: *mut SwsContext,
        srcSlice: *const *const u8,
        srcStride: *const c_int,
        srcSliceY: c_int,
        srcSliceH: c_int,
        dst: *mut *mut u8,
        dstStride: *const c_int,
    ) -> c_int;
    fn sws_freeContext(swsContext: *mut SwsContext);

    fn swr_alloc_set_opts2(
        ps: *mut *mut SwrContext,
        out_ch_layout: *mut AVChannelLayout,
        out_sample_fmt: c_int,
        out_sample_rate: c_int,
        in_ch_layout: *mut AVChannelLayout,
        in_sample_fmt: c_int,
        in_sample_rate: c_int,
        log_offset: c_int,
        log_ctx: *mut c_void,
    ) -> c_int;
    fn swr_init(s: *mut SwrContext) -> c_int;
    fn swr_convert(
        s: *mut SwrContext,
        out: *mut *mut u8,
        out_count: c_int,
        input: *mut *const u8,
        in_count: c_int,
    ) -> c_int;
    fn swr_get_delay(s: *mut SwrContext, base: i64) -> i64;
    fn swr_free(s: *mut *mut SwrContext);

    fn av_strerror(errnum: c_int, errbuf: *mut c_char, errbuf_size: usize) -> c_int;
}

pub fn probe_json() -> String {
    let avcodec_configuration = ffi_string(unsafe { avcodec_configuration() });
    let avcodec_license = ffi_string(unsafe { avcodec_license() });
    let avformat_configuration = ffi_string(unsafe { avformat_configuration() });
    let avutil_configuration = ffi_string(unsafe { avutil_configuration() });
    let has_vp9_decoder = !unsafe { avcodec_find_decoder(AV_CODEC_ID_VP9) }.is_null();
    let has_vp9_encoder = !unsafe { avcodec_find_encoder(AV_CODEC_ID_VP9) }.is_null();
    let has_libvpx_vp9_encoder = has_named_encoder("libvpx-vp9");
    let has_h264_encoder = has_working_h264_encoder();
    let has_libx264_encoder = has_named_encoder("libx264");
    let has_h264_videotoolbox_encoder = has_working_named_h264_encoder("h264_videotoolbox");
    let has_aac_encoder = !unsafe { avcodec_find_encoder(AV_CODEC_ID_AAC) }.is_null();

    serde_json::json!({
        "linked": true,
        "engine": "ffmpeg-linked",
        "has_vp9_decoder": has_vp9_decoder,
        "has_vp9_encoder": has_vp9_encoder,
        "has_libvpx_vp9_encoder": has_libvpx_vp9_encoder,
        "has_h264_encoder": has_h264_encoder,
        "has_libx264_encoder": has_libx264_encoder,
        "has_h264_videotoolbox_encoder": has_h264_videotoolbox_encoder,
        "has_aac_encoder": has_aac_encoder,
        "avcodec_license": avcodec_license,
        "avcodec_configuration": avcodec_configuration,
        "avformat_configuration": avformat_configuration,
        "avutil_configuration": avutil_configuration,
        "platform": std::env::consts::OS,
    })
    .to_string()
}

fn has_named_encoder(name: &str) -> bool {
    find_named_video_encoder(name).is_some_and(|encoder| !encoder.is_null())
}

fn find_named_video_encoder(name: &str) -> Option<*const AVCodec> {
    let Ok(name) = CString::new(name) else {
        return None;
    };
    Some(unsafe { avcodec_find_encoder_by_name(name.as_ptr()) })
}

fn has_working_h264_encoder() -> bool {
    unsafe {
        has_working_encoder(avcodec_find_encoder(AV_CODEC_ID_H264), "h264")
            || has_working_named_h264_encoder("libx264")
    }
}

fn has_working_named_h264_encoder(name: &str) -> bool {
    find_named_video_encoder(name)
        .is_some_and(|encoder| unsafe { has_working_encoder(encoder, name) })
}

unsafe fn has_working_encoder(encoder: *const AVCodec, selected_encoder_name: &str) -> bool {
    if encoder.is_null() {
        return false;
    }
    let Ok(_guard) = VIDEO_ENCODER_LOCK.lock() else {
        return false;
    };
    let Ok(context) = CodecContext::new(encoder) else {
        return false;
    };
    (*context.0).codec_type = AVMEDIA_TYPE_VIDEO;
    (*context.0).codec_id = AV_CODEC_ID_H264;
    (*context.0).width = 16;
    (*context.0).height = 16;
    (*context.0).pix_fmt = AV_PIX_FMT_YUV420P;
    (*context.0).time_base = AVRational { num: 1, den: 30 };
    (*context.0).bit_rate = 64_000;
    (*context.0).gop_size = 30;
    let mut options = HeaderOptions::new();
    if selected_encoder_name == "h264_videotoolbox" {
        if options.set("allow_sw", "1").is_err() {
            return false;
        }
    }
    open_video_encoder_with_retry(
        context.0,
        encoder,
        options.as_mut_ptr(),
        selected_encoder_name,
    ) >= 0
}

pub fn probe_media_file_json(source_path: &Path) -> SdkResult<String> {
    let source = CString::new(source_path.to_string_lossy().as_bytes()).map_err(|_| {
        SdkError::file_operation(format!(
            "media path contains interior nul byte: {}",
            source_path.display()
        ))
    })?;

    unsafe {
        let mut format_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut format_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open media input",
        )?;
        let format_context = FormatContext(format_context);
        check_ffmpeg(
            avformat_find_stream_info(format_context.0, ptr::null_mut()),
            "read media stream info",
        )?;

        let stream_count = usize::try_from((*format_context.0).nb_streams).map_err(|_| {
            SdkError::file_operation("ffmpeg reported a media stream count overflow")
        })?;
        let mut streams = Vec::with_capacity(stream_count);
        for index in 0..stream_count {
            let stream = *(*format_context.0).streams.add(index);
            if stream.is_null() || (*stream).codecpar.is_null() {
                continue;
            }
            let params = (*stream).codecpar;
            let rotation_degrees = stream_rotation_degrees(stream).unwrap_or(0);
            let (display_width, display_height) =
                display_dimensions((*params).width, (*params).height, rotation_degrees);
            streams.push(serde_json::json!({
                "index": (*stream).index,
                "type": media_type_name((*params).codec_type),
                "codec_id": (*params).codec_id,
                "codec_name": ffi_string(avcodec_get_name((*params).codec_id)),
                "width": positive_i32((*params).width),
                "height": positive_i32((*params).height),
                "display_width": positive_i32(display_width),
                "display_height": positive_i32(display_height),
                "rotation_degrees": rotation_degrees,
                "bit_rate": positive_i64((*params).bit_rate),
                "duration_ms": stream_duration_ms(stream),
                "nb_frames": positive_i64((*stream).nb_frames),
                "avg_frame_rate": rational_string((*stream).avg_frame_rate),
                "r_frame_rate": rational_string((*stream).r_frame_rate),
                "sample_aspect_ratio": rational_string((*params).sample_aspect_ratio),
            }));
        }

        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "path": source_path.to_string_lossy(),
            "stream_count": streams.len(),
            "streams": streams,
        })
        .to_string())
    }
}

pub fn decode_webm_first_frame_png(source_path: &Path, output_path: &Path) -> SdkResult<()> {
    decode_video_first_frame_png(source_path, output_path).map(|_| ())
}

pub fn decode_video_first_frame_png(
    source_path: &Path,
    output_path: &Path,
) -> SdkResult<(u32, u32)> {
    let (width, height, rgba) = decode_video_first_frame_rgba(source_path)?;
    write_png_rgba(output_path, width, height, &rgba)?;
    Ok((width, height))
}

/// Decodes the first frame to correctly oriented, unpremultiplied RGBA pixels.
pub(crate) fn decode_video_first_frame_rgba(source_path: &Path) -> SdkResult<(u32, u32, Vec<u8>)> {
    let source = CString::new(source_path.to_string_lossy().as_bytes()).map_err(|_| {
        SdkError::file_operation(format!(
            "video path contains interior nul byte: {}",
            source_path.display()
        ))
    })?;

    unsafe {
        let mut format_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut format_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open video input",
        )?;
        let format_context = FormatContext(format_context);
        check_ffmpeg(
            avformat_find_stream_info(format_context.0, ptr::null_mut()),
            "read video stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index = av_find_best_stream(
            format_context.0,
            AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut decoder,
            0,
        );
        if stream_index < 0 {
            return Err(ffmpeg_error("find video stream", stream_index));
        }
        if decoder.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg did not return a video decoder",
            ));
        }

        let codec_context = CodecContext::new(decoder)?;
        let stream = *(*format_context.0).streams.add(stream_index as usize);
        if stream.is_null() || (*stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found video stream without codec parameters",
            ));
        }
        let rotation_mode =
            RotationMode::from_degrees(stream_rotation_degrees(stream).unwrap_or(0));
        check_ffmpeg(
            avcodec_parameters_to_context(codec_context.0, (*stream).codecpar),
            "copy video codec parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(codec_context.0, decoder, ptr::null_mut()),
            "open video decoder",
        )?;

        let packet = Packet::new()?;
        let frame = Frame::new()?;
        decode_first_frame(
            format_context.0,
            codec_context.0,
            packet.0,
            frame.0,
            stream_index,
            rotation_mode,
        )
    }
}

pub fn decode_webm_frame_sequence_pngs(
    source_path: &Path,
    output_dir: &Path,
    max_frames: usize,
) -> SdkResult<(u32, Vec<String>)> {
    let source = CString::new(source_path.to_string_lossy().as_bytes()).map_err(|_| {
        SdkError::file_operation(format!(
            "webm path contains interior nul byte: {}",
            source_path.display()
        ))
    })?;
    std::fs::create_dir_all(output_dir).map_err(map_io_error)?;
    let max_frames = max_frames.clamp(1, MAX_WEBM_FRAME_SEQUENCE_FRAMES);

    unsafe {
        let mut format_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut format_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open webm input",
        )?;
        let format_context = FormatContext(format_context);
        check_ffmpeg(
            avformat_find_stream_info(format_context.0, ptr::null_mut()),
            "read webm stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index = av_find_best_stream(
            format_context.0,
            AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut decoder,
            0,
        );
        if stream_index < 0 {
            return Err(ffmpeg_error("find webm video stream", stream_index));
        }

        let codec_context = CodecContext::new(decoder)?;
        let stream = *(*format_context.0).streams.add(stream_index as usize);
        if stream.is_null() || (*stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found webm video stream without codec parameters",
            ));
        }
        check_ffmpeg(
            avcodec_parameters_to_context(codec_context.0, (*stream).codecpar),
            "copy webm codec parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(codec_context.0, decoder, ptr::null_mut()),
            "open webm video decoder",
        )?;

        let packet = Packet::new()?;
        let frame = Frame::new()?;
        let frame_duration_ms = frame_duration_ms_from_stream(stream);
        let frames = decode_frame_sequence(
            format_context.0,
            codec_context.0,
            packet.0,
            frame.0,
            stream_index,
            output_dir,
            max_frames,
        )?;
        Ok((frame_duration_ms, frames))
    }
}

pub struct WebmRgbaFrame {
    pub filename: String,
    pub width: u32,
    pub height: u32,
    pub byte_count: usize,
}

/// Decodes WebM into straight RGBA frames for the overlay renderer and cache consumers.
pub fn decode_webm_frame_sequence_rgba(
    source_path: &Path,
    output_dir: &Path,
    max_frames: usize,
) -> SdkResult<(u32, Vec<WebmRgbaFrame>)> {
    let source = CString::new(source_path.to_string_lossy().as_bytes()).map_err(|_| {
        SdkError::file_operation(format!(
            "webm path contains interior nul byte: {}",
            source_path.display()
        ))
    })?;
    std::fs::create_dir_all(output_dir).map_err(map_io_error)?;
    let max_frames = max_frames.clamp(1, MAX_WEBM_FRAME_SEQUENCE_FRAMES);

    unsafe {
        let mut format_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut format_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open webm input",
        )?;
        let format_context = FormatContext(format_context);
        check_ffmpeg(
            avformat_find_stream_info(format_context.0, ptr::null_mut()),
            "read webm stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index = av_find_best_stream(
            format_context.0,
            AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut decoder,
            0,
        );
        if stream_index < 0 {
            return Err(ffmpeg_error("find webm video stream", stream_index));
        }

        let stream = *(*format_context.0).streams.add(stream_index as usize);
        if stream.is_null() || (*stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found webm video stream without codec parameters",
            ));
        }
        let decoder = select_webm_alpha_decoder(stream, decoder)?;
        let codec_context = CodecContext::new(decoder)?;
        check_ffmpeg(
            avcodec_parameters_to_context(codec_context.0, (*stream).codecpar),
            "copy webm codec parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(codec_context.0, decoder, ptr::null_mut()),
            "open webm video decoder",
        )?;

        let packet = Packet::new()?;
        let frame = Frame::new()?;
        let frame_duration_ms = frame_duration_ms_from_stream(stream);
        let frames = decode_rgba_frame_sequence(
            format_context.0,
            codec_context.0,
            packet.0,
            frame.0,
            stream_index,
            output_dir,
            max_frames,
        )?;
        Ok((frame_duration_ms, frames))
    }
}

/// Selects a decoder that consumes the Matroska alpha payload for VP8 and VP9.
///
/// # Safety
/// The caller must supply a live stream with codec parameters from the same FFmpeg build.
unsafe fn select_webm_alpha_decoder(
    stream: *const AVStream,
    default: *const AVCodec,
) -> SdkResult<*const AVCodec> {
    let name = match (*(*stream).codecpar).codec_id {
        AV_CODEC_ID_VP8 => c"libvpx",
        AV_CODEC_ID_VP9 => c"libvpx-vp9",
        _ => return Ok(default),
    };
    let mode = av_dict_get((*stream).metadata, c"alpha_mode".as_ptr(), ptr::null(), 0);
    if mode.is_null() || CStr::from_ptr((*mode).value) != c"1" {
        return Ok(default);
    }
    let decoder = avcodec_find_decoder_by_name(name.as_ptr());
    if decoder.is_null() {
        return Err(crate::media::unsupported_error(format!(
            "transparent WebM requires the {} decoder",
            name.to_string_lossy()
        )));
    }
    tracing::debug!(decoder = ?name, "Using the WebM alpha decoder");
    Ok(decoder)
}

pub fn run_video_editor_task(
    op: &str,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
) -> SdkResult<String> {
    run_video_editor_task_with_progress(op, source_path, output_path, options, None, None)
}

pub fn run_video_editor_task_with_progress(
    op: &str,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
    progress_listener: Option<&dyn ProgressCallback>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    ensure_not_cancelled(cancellation_token)?;
    match op {
        "transmux" | "export_mp4" => {
            remux_media_file(op, source_path, output_path, options, None, cancellation_token)
        }
        "trim" => {
            let start_ms = json_i64_option(options, "start_ms")?.unwrap_or(0);
            let duration_ms = json_i64_option(options, "duration_ms")?;
            remux_media_file(
                op,
                source_path,
                output_path,
                options,
                Some(TrimWindow {
                    start_ms,
                    duration_ms,
                }),
                cancellation_token,
            )
        }
        "scale" => export_encoded_video_only(
            VideoEncodeTask {
                op: "scale",
                container: "mp4",
                codec_name: "h264",
                codec_id: AV_CODEC_ID_H264,
                requested_encoder_name: None,
                selected_encoder_name: selected_h264_encoder_name(options),
                missing_encoder_message:
                    "UnsupportedCodec: ffmpeg linked library does not provide an H.264 encoder",
            },
            source_path,
            output_path,
            options,
            progress_listener,
            None,
            cancellation_token,
        ),
        "export_webm" => export_encoded_video_only(
            VideoEncodeTask {
                op: "export_webm",
                container: "webm",
                codec_name: "vp9",
                codec_id: AV_CODEC_ID_VP9,
                requested_encoder_name: None,
                selected_encoder_name: "libvpx-vp9",
                missing_encoder_message:
                    "UnsupportedCodec: ffmpeg linked library does not provide requested video encoder: libvpx-vp9",
            },
            source_path,
            output_path,
            options,
            progress_listener,
            None,
            cancellation_token,
        ),
        "transcode" if is_copy_transcode_request(options) => {
            remux_media_file(op, source_path, output_path, options, None, cancellation_token)
        }
        "transcode" if is_h264_video_transcode_request(options) => {
            export_encoded_video_only(
                VideoEncodeTask {
                    op: "transcode",
                    container: "mp4",
                    codec_name: "h264",
                    codec_id: AV_CODEC_ID_H264,
                    requested_encoder_name: json_string_option(options, "video_codec"),
                    selected_encoder_name: selected_h264_encoder_name(options),
                    missing_encoder_message:
                        "UnsupportedCodec: ffmpeg linked library does not provide an H.264 encoder",
                },
                source_path,
                output_path,
                options,
                progress_listener,
                None,
                cancellation_token,
            )
        }
        "transcode" if is_aac_audio_transcode_request(options) => {
            export_audio_aac_mp4(op, source_path, output_path, options, cancellation_token)
        }
        "transcode" if is_pcm_audio_transcode_request(options) => {
            export_audio_pcm_wav(op, source_path, output_path, options, cancellation_token)
        }
        "transcode" => {
            Err(SdkError::file_operation(
                "media op 'transcode' requires supported video_codec=h264/audio_codec=none|copy, video_codec=none/audio_codec=aac/container=mp4, video_codec=none/audio_codec=pcm_s16le/container=wav, or video_codec=copy/audio_codec=copy for the linked FFmpeg C API executor; FFmpeg CLI is not supported in SDK/mobile runtimes",
            ))
        }
        _ => Err(SdkError::invalid_input(format!(
            "unsupported video editor op: {op}"
        ))),
    }
}

pub fn video_editor_output_extension(
    op: &str,
    options: &serde_json::Value,
) -> SdkResult<&'static str> {
    match op {
        "export_mp4" => Ok("mp4"),
        "export_webm" => Ok("webm"),
        "scale" => Ok("mp4"),
        "transcode" if is_h264_video_transcode_request(options) => Ok("mp4"),
        "transcode" if is_pcm_audio_transcode_request(options) => Ok("wav"),
        "trim" | "transmux" | "transcode" => {
            let container = options
                .get("container")
                .and_then(|value| value.as_str())
                .unwrap_or(if op == "transmux" { "mp4" } else { "mp4" });
            normalize_container_extension(container)
        }
        _ => Err(SdkError::invalid_input(format!(
            "unsupported video editor op: {op}"
        ))),
    }
}

pub fn mux_video_with_audio_mp4(
    video_path: &Path,
    audio_path: &Path,
    output_path: &Path,
) -> SdkResult<String> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(map_io_error)?;
    }

    let video = path_to_cstring(video_path, "composition video input")?;
    let audio = path_to_cstring(audio_path, "composition audio input")?;
    let output = path_to_cstring(output_path, "composition mux output")?;
    let format_name = CString::new("mp4")
        .map_err(|_| SdkError::file_operation("composition mux format contains nul byte"))?;

    unsafe {
        let mut video_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut video_context,
                video.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open composition video input",
        )?;
        let video_context = FormatContext(video_context);
        check_ffmpeg(
            avformat_find_stream_info(video_context.0, ptr::null_mut()),
            "read composition video stream info",
        )?;

        let mut audio_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut audio_context,
                audio.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open composition audio input",
        )?;
        let audio_context = FormatContext(audio_context);
        check_ffmpeg(
            avformat_find_stream_info(audio_context.0, ptr::null_mut()),
            "read composition audio stream info",
        )?;

        let mut video_decoder = ptr::null();
        let video_stream_index = av_find_best_stream(
            video_context.0,
            AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut video_decoder,
            0,
        );
        if video_stream_index < 0 {
            return Err(ffmpeg_error(
                "find composition video stream",
                video_stream_index,
            ));
        }
        let mut audio_decoder = ptr::null();
        let audio_stream_index = av_find_best_stream(
            audio_context.0,
            AVMEDIA_TYPE_AUDIO,
            -1,
            -1,
            &mut audio_decoder,
            0,
        );
        if audio_stream_index < 0 {
            return Err(ffmpeg_error(
                "find composition audio stream",
                audio_stream_index,
            ));
        }

        let input_video_stream = *(*video_context.0).streams.add(video_stream_index as usize);
        let input_audio_stream = *(*audio_context.0).streams.add(audio_stream_index as usize);
        if input_video_stream.is_null() || (*input_video_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "composition video input stream has no codec parameters",
            ));
        }
        if input_audio_stream.is_null() || (*input_audio_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "composition audio input stream has no codec parameters",
            ));
        }

        let mut output_context = ptr::null_mut();
        check_ffmpeg(
            avformat_alloc_output_context2(
                &mut output_context,
                ptr::null(),
                format_name.as_ptr(),
                output.as_ptr(),
            ),
            "allocate composition mux output context",
        )?;
        if output_context.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null composition mux output context",
            ));
        }
        let mut output_context = OutputFormatContext::new(output_context);

        let output_video_stream = avformat_new_stream(output_context.context, ptr::null());
        if output_video_stream.is_null() || (*output_video_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not create composition video output stream",
            ));
        }
        check_ffmpeg(
            avcodec_parameters_copy(
                (*output_video_stream).codecpar,
                (*input_video_stream).codecpar,
            ),
            "copy composition video codec parameters",
        )?;
        (*(*output_video_stream).codecpar).codec_tag = 0;
        (*output_video_stream).time_base = (*input_video_stream).time_base;

        let output_audio_stream = avformat_new_stream(output_context.context, ptr::null());
        if output_audio_stream.is_null() || (*output_audio_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not create composition audio output stream",
            ));
        }
        check_ffmpeg(
            avcodec_parameters_copy(
                (*output_audio_stream).codecpar,
                (*input_audio_stream).codecpar,
            ),
            "copy composition audio codec parameters",
        )?;
        (*(*output_audio_stream).codecpar).codec_tag = 0;
        (*output_audio_stream).time_base = (*input_audio_stream).time_base;

        let oformat = (*output_context.context).oformat;
        if oformat.is_null() {
            return Err(SdkError::file_operation(
                "composition mux output context has no muxer",
            ));
        }
        if (*oformat).flags & AVFMT_NOFILE == 0 {
            check_ffmpeg(
                avio_open(
                    &mut (*output_context.context).pb,
                    output.as_ptr(),
                    AVIO_FLAG_WRITE,
                ),
                "open composition mux output io",
            )?;
            output_context.mark_io_open();
        }

        let mut header_options = HeaderOptions::new();
        header_options.set("movflags", "faststart")?;
        check_ffmpeg(
            avformat_write_header(output_context.context, header_options.as_mut_ptr()),
            "write composition mux output header",
        )?;

        let packet = Packet::new()?;
        let mut video_packets_written = 0_u64;
        let mut audio_packets_written = 0_u64;
        loop {
            let read = av_read_frame(video_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read composition video packet", read));
            }
            if (*packet.0).stream_index != video_stream_index {
                av_packet_unref(packet.0);
                continue;
            }
            av_packet_rescale_ts(
                packet.0,
                (*input_video_stream).time_base,
                (*output_video_stream).time_base,
            );
            (*packet.0).stream_index = (*output_video_stream).index;
            check_ffmpeg(
                av_interleaved_write_frame(output_context.context, packet.0),
                "write composition video packet",
            )?;
            video_packets_written += 1;
        }

        loop {
            let read = av_read_frame(audio_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read composition audio packet", read));
            }
            if (*packet.0).stream_index != audio_stream_index {
                av_packet_unref(packet.0);
                continue;
            }
            av_packet_rescale_ts(
                packet.0,
                (*input_audio_stream).time_base,
                (*output_audio_stream).time_base,
            );
            (*packet.0).stream_index = (*output_audio_stream).index;
            check_ffmpeg(
                av_interleaved_write_frame(output_context.context, packet.0),
                "write composition audio packet",
            )?;
            audio_packets_written += 1;
        }

        check_ffmpeg(
            av_write_trailer(output_context.context),
            "write composition mux output trailer",
        )?;
        drop(output_context);

        if video_packets_written == 0 {
            return Err(SdkError::file_operation(
                "composition mux wrote no video packets",
            ));
        }
        if audio_packets_written == 0 {
            return Err(SdkError::file_operation(
                "composition mux wrote no audio packets",
            ));
        }

        let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "op": "mux_video_with_audio_mp4",
            "input": {
                "video_path": video_path.to_string_lossy(),
                "audio_path": audio_path.to_string_lossy(),
            },
            "output": {
                "local_path": output_path.to_string_lossy(),
                "container": "mp4",
                "size_bytes": metadata.len(),
            },
            "video_packets_written": video_packets_written,
            "audio_packets_written": audio_packets_written,
        })
        .to_string())
    }
}

pub struct StaticImageOverlay {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub center_x: f64,
    pub center_y: f64,
    pub width_ratio: f64,
    pub height_ratio: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub scale: f64,
    pub opacity: f64,
    pub rotation_deg: f64,
    pub keyframes: Vec<OverlayKeyframe>,
    pub frame_duration_ms: u32,
}

pub struct AnimatedRgbaOverlayFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub struct AnimatedRgbaOverlay {
    pub kind: String,
    pub frames: Vec<AnimatedRgbaOverlayFrame>,
    pub frame_duration_ms: u32,
    pub center_x: f64,
    pub center_y: f64,
    pub width_ratio: f64,
    pub height_ratio: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub scale: f64,
    pub opacity: f64,
    pub rotation_deg: f64,
    pub keyframes: Vec<OverlayKeyframe>,
    pub timeline_frame_duration_ms: u32,
}

#[derive(Clone, Debug)]
pub struct OverlayKeyframe {
    pub at_ms: i64,
    pub center_x: Option<f64>,
    pub center_y: Option<f64>,
    pub scale: Option<f64>,
    pub rotation_deg: Option<f64>,
    pub opacity: Option<f64>,
    pub interpolation: String,
}

#[derive(Clone, Copy)]
struct SampledOverlayTransform {
    center_x: f64,
    center_y: f64,
    scale: f64,
    rotation_deg: f64,
    opacity: f64,
}

impl StaticImageOverlay {
    fn sample_at_frame(&self, frame_index: u64) -> SampledOverlayTransform {
        sample_overlay_transform(
            SampledOverlayTransform {
                center_x: self.center_x,
                center_y: self.center_y,
                scale: self.scale,
                rotation_deg: self.rotation_deg,
                opacity: self.opacity,
            },
            &self.keyframes,
            frame_index,
            self.frame_duration_ms,
        )
    }
}

fn sample_overlay_transform(
    base: SampledOverlayTransform,
    keyframes: &[OverlayKeyframe],
    frame_index: u64,
    frame_duration_ms: u32,
) -> SampledOverlayTransform {
    if keyframes.is_empty() {
        return base;
    }
    let at_ms = i64::try_from(frame_index)
        .ok()
        .and_then(|frame| frame.checked_mul(i64::from(frame_duration_ms.max(1))))
        .unwrap_or(i64::MAX);
    let Some(first) = keyframes.first() else {
        return base;
    };
    if at_ms <= first.at_ms {
        return apply_keyframe(base, first);
    }
    for pair in keyframes.windows(2) {
        let left = &pair[0];
        let right = &pair[1];
        if at_ms >= left.at_ms && at_ms <= right.at_ms {
            if left.interpolation == "hold" || right.at_ms <= left.at_ms {
                return apply_keyframe(base, left);
            }
            let t =
                ((at_ms - left.at_ms) as f64 / (right.at_ms - left.at_ms) as f64).clamp(0.0, 1.0);
            return interpolate_keyframes(base, left, right, t);
        }
    }
    keyframes
        .last()
        .map(|keyframe| apply_keyframe(base, keyframe))
        .unwrap_or(base)
}

fn apply_keyframe(
    base: SampledOverlayTransform,
    keyframe: &OverlayKeyframe,
) -> SampledOverlayTransform {
    SampledOverlayTransform {
        center_x: keyframe.center_x.unwrap_or(base.center_x),
        center_y: keyframe.center_y.unwrap_or(base.center_y),
        scale: keyframe.scale.unwrap_or(base.scale),
        rotation_deg: keyframe.rotation_deg.unwrap_or(base.rotation_deg),
        opacity: keyframe.opacity.unwrap_or(base.opacity),
    }
}

fn interpolate_keyframes(
    base: SampledOverlayTransform,
    left: &OverlayKeyframe,
    right: &OverlayKeyframe,
    t: f64,
) -> SampledOverlayTransform {
    let left = apply_keyframe(base, left);
    let right = apply_keyframe(base, right);
    SampledOverlayTransform {
        center_x: lerp(left.center_x, right.center_x, t),
        center_y: lerp(left.center_y, right.center_y, t),
        scale: lerp(left.scale, right.scale, t),
        rotation_deg: lerp(left.rotation_deg, right.rotation_deg, t),
        opacity: lerp(left.opacity, right.opacity, t),
    }
}

fn lerp(left: f64, right: f64, t: f64) -> f64 {
    left + (right - left) * t
}

pub enum VideoOverlay<'a> {
    StaticImage(&'a StaticImageOverlay),
    AnimatedRgba(&'a AnimatedRgbaOverlay),
}

pub fn export_video_with_static_image_overlay_mp4(
    source_path: &Path,
    overlay: StaticImageOverlay,
    output_path: &Path,
    options: &serde_json::Value,
    progress_listener: Option<&dyn ProgressCallback>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    export_encoded_video_only(
        VideoEncodeTask {
            op: "overlay_image",
            container: "mp4",
            codec_name: "h264",
            codec_id: AV_CODEC_ID_H264,
            requested_encoder_name: json_string_option(options, "video_codec"),
            selected_encoder_name: selected_h264_encoder_name(options),
            missing_encoder_message:
                "UnsupportedCodec: ffmpeg linked library does not provide an H.264 encoder",
        },
        source_path,
        output_path,
        options,
        progress_listener,
        Some(VideoOverlay::StaticImage(&overlay)),
        cancellation_token,
    )
}

pub fn export_video_with_animated_rgba_overlay_mp4(
    source_path: &Path,
    overlay: AnimatedRgbaOverlay,
    output_path: &Path,
    options: &serde_json::Value,
    progress_listener: Option<&dyn ProgressCallback>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    if overlay.frames.is_empty() {
        return Err(SdkError::file_operation(
            "animated RGBA overlay requires at least one frame",
        ));
    }
    export_encoded_video_only(
        VideoEncodeTask {
            op: "overlay_webm",
            container: "mp4",
            codec_name: "h264",
            codec_id: AV_CODEC_ID_H264,
            requested_encoder_name: json_string_option(options, "video_codec"),
            selected_encoder_name: selected_h264_encoder_name(options),
            missing_encoder_message:
                "UnsupportedCodec: ffmpeg linked library does not provide an H.264 encoder",
        },
        source_path,
        output_path,
        options,
        progress_listener,
        Some(VideoOverlay::AnimatedRgba(&overlay)),
        cancellation_token,
    )
}

fn normalize_container_extension(container: &str) -> SdkResult<&'static str> {
    match container {
        "mp4" | "m4v" => Ok("mp4"),
        "mov" | "quicktime" => Ok("mov"),
        "webm" => Ok("webm"),
        "mkv" | "matroska" => Ok("mkv"),
        "wav" | "wave" => Ok("wav"),
        other => Err(SdkError::invalid_input(format!(
            "unsupported media output container: {other}"
        ))),
    }
}

fn json_i64_option(options: &serde_json::Value, key: &str) -> SdkResult<Option<i64>> {
    let Some(value) = options.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_i64() else {
        return Err(SdkError::invalid_input(format!(
            "media option '{key}' must be an integer"
        )));
    };
    if number < 0 {
        return Err(SdkError::invalid_input(format!(
            "media option '{key}' must be non-negative"
        )));
    }
    Ok(Some(number))
}

fn json_f64_option(options: &serde_json::Value, key: &str) -> SdkResult<Option<f64>> {
    let Some(value) = options.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_f64() else {
        return Err(SdkError::invalid_input(format!(
            "media option '{key}' must be a number"
        )));
    };
    if !number.is_finite() {
        return Err(SdkError::invalid_input(format!(
            "media option '{key}' must be finite"
        )));
    }
    Ok(Some(number))
}

fn is_copy_transcode_request(options: &serde_json::Value) -> bool {
    let video_copy = json_string_option(options, "video_codec")
        .map(|codec| codec.eq_ignore_ascii_case("copy"))
        .unwrap_or(false);
    let audio_copy = json_string_option(options, "audio_codec")
        .map(|codec| codec.eq_ignore_ascii_case("copy"))
        .unwrap_or(false);
    let no_filter_options = [
        "width",
        "height",
        "resolution_preset",
        "scale",
        "video_filter",
        "audio_filter",
    ]
    .iter()
    .all(|key| options.get(*key).is_none());
    video_copy && audio_copy && no_filter_options
}

fn is_h264_video_transcode_request(options: &serde_json::Value) -> bool {
    let video_h264 = json_string_option(options, "video_codec")
        .map(|codec| matches!(codec.to_ascii_lowercase().as_str(), "h264" | "libx264"))
        .unwrap_or(false);
    let supported_audio_mode = json_string_option(options, "audio_codec")
        .map(|codec| {
            matches!(
                codec.to_ascii_lowercase().as_str(),
                "none" | "disabled" | "copy"
            )
        })
        .unwrap_or(false);
    video_h264 && supported_audio_mode
}

fn is_pcm_audio_transcode_request(options: &serde_json::Value) -> bool {
    let video_disabled = json_string_option(options, "video_codec")
        .map(|codec| matches!(codec.to_ascii_lowercase().as_str(), "none" | "disabled"))
        .unwrap_or(false);
    let audio_pcm = json_string_option(options, "audio_codec")
        .map(|codec| {
            matches!(
                codec.to_ascii_lowercase().as_str(),
                "pcm_s16le" | "pcm" | "wav"
            )
        })
        .unwrap_or(false);
    let container_wav = json_string_option(options, "container")
        .map(|container| matches!(container.to_ascii_lowercase().as_str(), "wav" | "wave"))
        .unwrap_or(false);
    video_disabled && audio_pcm && container_wav
}

fn is_aac_audio_transcode_request(options: &serde_json::Value) -> bool {
    let video_disabled = json_string_option(options, "video_codec")
        .map(|codec| matches!(codec.to_ascii_lowercase().as_str(), "none" | "disabled"))
        .unwrap_or(false);
    let audio_aac = json_string_option(options, "audio_codec")
        .map(|codec| matches!(codec.to_ascii_lowercase().as_str(), "aac"))
        .unwrap_or(false);
    let container_mp4 = json_string_option(options, "container")
        .map(|container| matches!(container.to_ascii_lowercase().as_str(), "mp4" | "m4v"))
        .unwrap_or(false);
    video_disabled && audio_aac && container_mp4
}

fn json_string_option<'a>(options: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    options.get(key).and_then(|value| value.as_str())
}

fn remux_media_file(
    op: &str,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
    trim: Option<TrimWindow>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    ensure_not_cancelled(cancellation_token)?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(map_io_error)?;
    }

    let source = path_to_cstring(source_path, "media input")?;
    let output = path_to_cstring(output_path, "media output")?;
    let format_name = video_editor_output_extension(op, options)?;
    let format_name = CString::new(format_name)
        .map_err(|_| SdkError::file_operation("media output format contains interior nul byte"))?;

    unsafe {
        let mut input_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut input_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open media input",
        )?;
        let input_context = FormatContext(input_context);
        check_ffmpeg(
            avformat_find_stream_info(input_context.0, ptr::null_mut()),
            "read media stream info",
        )?;
        ensure_not_cancelled(cancellation_token)?;
        if let Some(trim) = trim {
            if trim.start_ms > 0 {
                let seek_timestamp = trim
                    .start_ms
                    .checked_mul(AV_TIME_BASE)
                    .and_then(|value| value.checked_div(1000))
                    .ok_or_else(|| SdkError::invalid_input("media trim start_ms overflow"))?;
                check_ffmpeg(
                    av_seek_frame(input_context.0, -1, seek_timestamp, AVSEEK_FLAG_BACKWARD),
                    "seek media input for trim",
                )?;
            }
        }

        let mut output_context = ptr::null_mut();
        check_ffmpeg(
            avformat_alloc_output_context2(
                &mut output_context,
                ptr::null(),
                format_name.as_ptr(),
                output.as_ptr(),
            ),
            "allocate media output context",
        )?;
        if output_context.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null media output context",
            ));
        }
        let mut output_context = OutputFormatContext::new(output_context);

        let stream_count = usize::try_from((*input_context.0).nb_streams).map_err(|_| {
            SdkError::file_operation("ffmpeg reported a media stream count overflow")
        })?;
        let mut stream_map = vec![-1; stream_count];
        for (input_index, mapped_index) in stream_map.iter_mut().enumerate() {
            let input_stream = *(*input_context.0).streams.add(input_index);
            if input_stream.is_null() || (*input_stream).codecpar.is_null() {
                continue;
            }
            let codec_type = (*(*input_stream).codecpar).codec_type;
            if !matches!(
                codec_type,
                AVMEDIA_TYPE_VIDEO | AVMEDIA_TYPE_AUDIO | AVMEDIA_TYPE_SUBTITLE
            ) {
                continue;
            }
            let output_stream = avformat_new_stream(output_context.context, ptr::null());
            if output_stream.is_null() || (*output_stream).codecpar.is_null() {
                return Err(SdkError::file_operation(
                    "ffmpeg could not create media output stream",
                ));
            }
            check_ffmpeg(
                avcodec_parameters_copy((*output_stream).codecpar, (*input_stream).codecpar),
                "copy media stream codec parameters",
            )?;
            (*(*output_stream).codecpar).codec_tag = 0;
            (*output_stream).time_base = (*input_stream).time_base;
            *mapped_index = (*output_stream).index;
        }

        if stream_map.iter().all(|index| *index < 0) {
            return Err(SdkError::file_operation(
                "ffmpeg found no remuxable audio, video, or subtitle streams",
            ));
        }

        let oformat = (*output_context.context).oformat;
        if oformat.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg media output context has no muxer",
            ));
        }
        if (*oformat).flags & AVFMT_NOFILE == 0 {
            check_ffmpeg(
                avio_open(
                    &mut (*output_context.context).pb,
                    output.as_ptr(),
                    AVIO_FLAG_WRITE,
                ),
                "open media output io",
            )?;
            output_context.mark_io_open();
        }

        let mut header_options = HeaderOptions::new();
        if op == "export_mp4" {
            header_options.set("movflags", "faststart")?;
        }
        check_ffmpeg(
            avformat_write_header(output_context.context, header_options.as_mut_ptr()),
            "write media output header",
        )?;

        let packet = Packet::new()?;
        let mut packets_written = 0_u64;
        loop {
            ensure_not_cancelled(cancellation_token)?;
            let read = av_read_frame(input_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read media packet", read));
            }

            let input_stream_index = (*packet.0).stream_index;
            if input_stream_index < 0 {
                av_packet_unref(packet.0);
                continue;
            }
            let input_stream_index = usize::try_from(input_stream_index).map_err(|_| {
                SdkError::file_operation("ffmpeg reported negative media stream index")
            })?;
            if input_stream_index >= stream_map.len() || stream_map[input_stream_index] < 0 {
                av_packet_unref(packet.0);
                continue;
            }

            let input_stream = *(*input_context.0).streams.add(input_stream_index);
            let output_stream_index = stream_map[input_stream_index];
            let output_stream = *(*output_context.context)
                .streams
                .add(output_stream_index as usize);
            if input_stream.is_null() || output_stream.is_null() {
                av_packet_unref(packet.0);
                continue;
            }

            if let Some(trim) = trim {
                if let Some(timestamp_ms) = packet_timestamp_ms(packet.0, (*input_stream).time_base)
                {
                    if timestamp_ms < trim.start_ms {
                        av_packet_unref(packet.0);
                        continue;
                    }
                    if trim.end_ms().is_some_and(|end_ms| timestamp_ms > end_ms) {
                        av_packet_unref(packet.0);
                        break;
                    }
                }
            }

            av_packet_rescale_ts(
                packet.0,
                (*input_stream).time_base,
                (*output_stream).time_base,
            );
            if let Some(trim) = trim {
                shift_packet_timestamp_to_trim_start(packet.0, (*output_stream).time_base, trim)?;
            }
            (*packet.0).stream_index = output_stream_index;
            check_ffmpeg(
                av_interleaved_write_frame(output_context.context, packet.0),
                "write media packet",
            )?;
            packets_written += 1;
        }

        ensure_not_cancelled(cancellation_token)?;
        check_ffmpeg(
            av_write_trailer(output_context.context),
            "write media output trailer",
        )?;
        drop(output_context);

        let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "op": op,
            "input": {
                "local_path": source_path.to_string_lossy(),
            },
            "output": {
                "local_path": output_path.to_string_lossy(),
                "container": format_name.to_string_lossy(),
                "size_bytes": metadata.len(),
            },
            "start_ms": trim.map(|trim| trim.start_ms),
            "duration_ms": trim.and_then(|trim| trim.duration_ms),
            "packets_written": packets_written,
        })
        .to_string())
    }
}

fn path_to_cstring(path: &Path, label: &str) -> SdkResult<CString> {
    CString::new(path.to_string_lossy().as_bytes()).map_err(|_| {
        SdkError::file_operation(format!(
            "{label} path contains interior nul byte: {}",
            path.display()
        ))
    })
}

#[derive(Clone, Copy)]
struct VideoEncodeTask<'a> {
    op: &'static str,
    container: &'static str,
    codec_name: &'static str,
    codec_id: c_int,
    requested_encoder_name: Option<&'a str>,
    selected_encoder_name: &'static str,
    missing_encoder_message: &'static str,
}

struct MediaTaskProgressReporter<'a> {
    listener: Option<&'a dyn ProgressCallback>,
    total: u64,
    last_reported: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RotationMode {
    None,
    Rotate90,
    Rotate180,
    Rotate270,
}

impl RotationMode {
    fn from_degrees(degrees: i32) -> Self {
        match normalize_rotation_degrees(degrees) {
            90 => Self::Rotate90,
            180 => Self::Rotate180,
            270 => Self::Rotate270,
            _ => Self::None,
        }
    }

    fn swaps_dimensions(self) -> bool {
        matches!(self, Self::Rotate90 | Self::Rotate270)
    }
}

impl<'a> MediaTaskProgressReporter<'a> {
    fn new(listener: Option<&'a dyn ProgressCallback>, total: u64) -> Self {
        Self {
            listener,
            total: total.max(1),
            last_reported: 0,
        }
    }

    fn report(&mut self, current: u64) {
        let current = current.min(self.total);
        if current == self.last_reported && current != self.total {
            return;
        }
        if let Some(listener) = self.listener {
            listener.on_progress(current, self.total);
        }
        self.last_reported = current;
    }

    fn report_frame_count(&mut self, frames_encoded: u64) {
        if frames_encoded == 0 {
            return;
        }
        if frames_encoded == self.total || frames_encoded.saturating_sub(self.last_reported) >= 10 {
            self.report(frames_encoded);
        }
    }

    fn finish(&mut self) {
        self.report(self.total);
    }
}

fn export_encoded_video_only(
    task: VideoEncodeTask,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
    progress_listener: Option<&dyn ProgressCallback>,
    video_overlay: Option<VideoOverlay<'_>>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    ensure_not_cancelled(cancellation_token)?;
    validate_video_encode_task_options(task, options)?;
    let _video_encoder_guard = VIDEO_ENCODER_LOCK
        .lock()
        .map_err(|_| SdkError::file_operation("video encoder lock is poisoned"))?;
    let copy_audio = task.op == "transcode"
        && json_string_option(options, "audio_codec")
            .map(|codec| codec.eq_ignore_ascii_case("copy"))
            .unwrap_or(false);
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(map_io_error)?;
    }

    let source = path_to_cstring(source_path, "media input")?;
    let output = path_to_cstring(output_path, "media output")?;
    let format_name = CString::new(task.container)
        .map_err(|_| SdkError::file_operation("media output format contains interior nul byte"))?;

    unsafe {
        let mut input_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut input_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open media input",
        )?;
        let input_context = FormatContext(input_context);
        check_ffmpeg(
            avformat_find_stream_info(input_context.0, ptr::null_mut()),
            "read media stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index =
            av_find_best_stream(input_context.0, AVMEDIA_TYPE_VIDEO, -1, -1, &mut decoder, 0);
        if stream_index < 0 {
            return Err(ffmpeg_error("find media video stream", stream_index));
        }
        if decoder.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg did not return a video decoder",
            ));
        }
        let input_stream = *(*input_context.0).streams.add(stream_index as usize);
        if input_stream.is_null() || (*input_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found media video stream without codec parameters",
            ));
        }
        let audio_stream_index = if copy_audio {
            let mut audio_decoder = ptr::null();
            let audio_stream_index = av_find_best_stream(
                input_context.0,
                AVMEDIA_TYPE_AUDIO,
                -1,
                stream_index,
                &mut audio_decoder,
                0,
            );
            if audio_stream_index < 0 {
                return Err(ffmpeg_error(
                    "find media audio stream for copy",
                    audio_stream_index,
                ));
            }
            Some(audio_stream_index)
        } else {
            None
        };

        let decoder_context = CodecContext::new(decoder)?;
        check_ffmpeg(
            avcodec_parameters_to_context(decoder_context.0, (*input_stream).codecpar),
            "copy media video decoder parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(decoder_context.0, decoder, ptr::null_mut()),
            "open media video decoder",
        )?;

        let input_rotation_degrees = stream_rotation_degrees(input_stream).unwrap_or(0);
        let rotation_mode = RotationMode::from_degrees(input_rotation_degrees);
        let (target_width, target_height) = resolve_video_dimensions(
            options,
            (*decoder_context.0).width,
            (*decoder_context.0).height,
            rotation_mode.swaps_dimensions(),
        )?;
        let source_bitrate = {
            let codec_bitrate = (*(*input_stream).codecpar).bit_rate;
            if codec_bitrate > 0 {
                Some(codec_bitrate)
            } else {
                None
            }
        };
        let copy_decision = if rotation_mode == RotationMode::None && video_overlay.is_none() {
            should_copy_source_for_selected_quality(
                options,
                source_bitrate,
                (*decoder_context.0).width,
                (*decoder_context.0).height,
            )?
        } else {
            QualityCopyDecision::Encode
        };
        if let QualityCopyDecision::CopySource(reason) = copy_decision {
            drop(input_context);
            std::fs::copy(source_path, output_path).map_err(map_io_error)?;
            let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
            if let Some(listener) = progress_listener {
                listener.on_progress(100, 100);
            }
            return Ok(serde_json::json!({
                "engine": "ffmpeg-linked",
                "op": task.op,
                "input": {
                    "local_path": source_path.to_string_lossy(),
                },
                "output": {
                    "local_path": output_path.to_string_lossy(),
                    "container": task.container,
                    "size_bytes": metadata.len(),
                },
                "video_codec": task.codec_name,
                "requested_video_encoder": task.requested_encoder_name.unwrap_or(task.codec_name),
                "selected_video_encoder": "copy",
                "audio_codec": if copy_audio {
                    serde_json::Value::String("copy".to_string())
                } else {
                    serde_json::Value::Null
                },
                "width": target_width,
                "height": target_height,
                "input_rotation_degrees": input_rotation_degrees,
                "rotation_normalized": false,
                "source_bitrate": source_bitrate,
                "source_copied": true,
                "skipped_reencode": true,
                "skip_reason": reason,
                "frames_encoded": 0_u64,
                "audio_packets_written": 0_u64,
                "packets_written": 0_u64,
            })
            .to_string());
        }
        let duration_ms = json_i64_option(options, "duration_ms")?;
        let start_ms = json_i64_option(options, "start_ms")?.unwrap_or(0);
        let total_video_frames = estimate_video_frame_total(input_stream, duration_ms);
        let mut progress = MediaTaskProgressReporter::new(progress_listener, total_video_frames);

        let mut selected_video_encoder = task.selected_encoder_name;
        let mut encoder = find_video_encoder(task)?;
        if encoder.is_null() {
            return Err(SdkError::file_operation(task.missing_encoder_message));
        }
        let mut encoder_context = CodecContext::new(encoder)?;
        (*encoder_context.0).codec_type = AVMEDIA_TYPE_VIDEO;
        (*encoder_context.0).codec_id = task.codec_id;
        (*encoder_context.0).width = target_width;
        (*encoder_context.0).height = target_height;
        (*encoder_context.0).pix_fmt = AV_PIX_FMT_YUV420P;
        (*encoder_context.0).time_base = encoder_time_base_from_stream(input_stream);
        (*encoder_context.0).bit_rate =
            json_i64_option(options, "video_bitrate")?.unwrap_or(400_000);
        (*encoder_context.0).gop_size = 30;

        let mut output_context = ptr::null_mut();
        check_ffmpeg(
            avformat_alloc_output_context2(
                &mut output_context,
                ptr::null(),
                format_name.as_ptr(),
                output.as_ptr(),
            ),
            "allocate encoded video output context",
        )?;
        if output_context.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null encoded video output context",
            ));
        }
        let mut output_context = OutputFormatContext::new(output_context);
        if !(*output_context.context).oformat.is_null()
            && (*(*output_context.context).oformat).flags & AVFMT_GLOBALHEADER != 0
        {
            (*encoder_context.0).flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
        }

        let mut encoder_options = HeaderOptions::new();
        if selected_video_encoder == "h264_videotoolbox" {
            encoder_options.set("allow_sw", "1")?;
        }
        let open_encoder = open_video_encoder_with_retry(
            encoder_context.0,
            encoder,
            encoder_options.as_mut_ptr(),
            selected_video_encoder,
        );
        if open_encoder < 0 && task.codec_id == AV_CODEC_ID_H264 && has_named_encoder("libx264") {
            tracing::warn!(
                error_code = open_encoder,
                "linked H.264 encoder unavailable; falling back to libx264"
            );
            encoder = find_named_video_encoder("libx264").ok_or_else(|| {
                SdkError::file_operation(
                    "UnsupportedCodec: ffmpeg linked library does not provide requested video encoder: libx264",
                )
            })?;
            selected_video_encoder = "libx264";
            encoder_context = CodecContext::new(encoder)?;
            (*encoder_context.0).codec_type = AVMEDIA_TYPE_VIDEO;
            (*encoder_context.0).codec_id = task.codec_id;
            (*encoder_context.0).width = target_width;
            (*encoder_context.0).height = target_height;
            (*encoder_context.0).pix_fmt = AV_PIX_FMT_YUV420P;
            (*encoder_context.0).time_base = encoder_time_base_from_stream(input_stream);
            (*encoder_context.0).bit_rate =
                json_i64_option(options, "video_bitrate")?.unwrap_or(400_000);
            (*encoder_context.0).gop_size = 30;
            if !(*output_context.context).oformat.is_null()
                && (*(*output_context.context).oformat).flags & AVFMT_GLOBALHEADER != 0
            {
                (*encoder_context.0).flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
            }
            check_ffmpeg(
                open_video_encoder_with_retry(
                    encoder_context.0,
                    encoder,
                    ptr::null_mut(),
                    selected_video_encoder,
                ),
                "open fallback video encoder",
            )?;
        } else {
            if open_encoder < 0 && task.codec_id == AV_CODEC_ID_H264 {
                return Err(SdkError::file_operation(
                    "UnsupportedCodec: ffmpeg linked library does not provide an H.264 encoder that can be opened on this device",
                ));
            }
            check_ffmpeg(open_encoder, "open video encoder")?;
        }

        let output_stream = avformat_new_stream(output_context.context, ptr::null());
        if output_stream.is_null() || (*output_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not create encoded video stream",
            ));
        }
        (*output_stream).time_base = (*encoder_context.0).time_base;
        check_ffmpeg(
            avcodec_parameters_from_context((*output_stream).codecpar, encoder_context.0),
            "copy video encoder parameters",
        )?;
        let output_audio_stream = if let Some(audio_stream_index) = audio_stream_index {
            let input_audio_stream = *(*input_context.0).streams.add(audio_stream_index as usize);
            if input_audio_stream.is_null() || (*input_audio_stream).codecpar.is_null() {
                return Err(SdkError::file_operation(
                    "ffmpeg found media audio stream without codec parameters",
                ));
            }
            let output_audio_stream = avformat_new_stream(output_context.context, ptr::null());
            if output_audio_stream.is_null() || (*output_audio_stream).codecpar.is_null() {
                return Err(SdkError::file_operation(
                    "ffmpeg could not create copied audio stream",
                ));
            }
            check_ffmpeg(
                avcodec_parameters_copy(
                    (*output_audio_stream).codecpar,
                    (*input_audio_stream).codecpar,
                ),
                "copy audio stream codec parameters",
            )?;
            (*(*output_audio_stream).codecpar).codec_tag = 0;
            (*output_audio_stream).time_base = (*input_audio_stream).time_base;
            Some(output_audio_stream)
        } else {
            None
        };

        let oformat = (*output_context.context).oformat;
        if oformat.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg encoded video output has no muxer",
            ));
        }
        if (*oformat).flags & AVFMT_NOFILE == 0 {
            check_ffmpeg(
                avio_open(
                    &mut (*output_context.context).pb,
                    output.as_ptr(),
                    AVIO_FLAG_WRITE,
                ),
                "open encoded video output io",
            )?;
            output_context.mark_io_open();
        }
        let mut header_options = HeaderOptions::new();
        if task.container == "mp4" {
            header_options.set("movflags", "faststart")?;
        }
        check_ffmpeg(
            avformat_write_header(output_context.context, header_options.as_mut_ptr()),
            "write encoded video output header",
        )?;

        let packet = Packet::new()?;
        let encoded_packet = Packet::new()?;
        let decoded_frame = Frame::new()?;
        let scaled_frame = Frame::new()?;
        (*scaled_frame.0).format = AV_PIX_FMT_YUV420P;
        let scale_width = if rotation_mode.swaps_dimensions() {
            target_height
        } else {
            target_width
        };
        let scale_height = if rotation_mode.swaps_dimensions() {
            target_width
        } else {
            target_height
        };
        (*scaled_frame.0).width = scale_width;
        (*scaled_frame.0).height = scale_height;
        check_ffmpeg(
            av_frame_get_buffer(scaled_frame.0, 0),
            "allocate scaled video frame buffer",
        )?;
        let rotated_frame = if rotation_mode == RotationMode::None {
            None
        } else {
            let frame = Frame::new()?;
            (*frame.0).format = AV_PIX_FMT_YUV420P;
            (*frame.0).width = target_width;
            (*frame.0).height = target_height;
            check_ffmpeg(
                av_frame_get_buffer(frame.0, 0),
                "allocate rotated video frame buffer",
            )?;
            Some(frame)
        };
        let sws = SwsContextGuard(sws_getContext(
            (*decoder_context.0).width,
            (*decoder_context.0).height,
            (*decoder_context.0).pix_fmt,
            scale_width,
            scale_height,
            AV_PIX_FMT_YUV420P,
            SWS_BILINEAR,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        ));
        if sws.0.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not create video scale context",
            ));
        }

        let mut frames_encoded = 0_u64;
        let mut packets_written = 0_u64;
        let mut audio_packets_written = 0_u64;
        loop {
            ensure_not_cancelled(cancellation_token)?;
            let read = av_read_frame(input_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read media video packet", read));
            }
            if (*packet.0).stream_index != stream_index {
                if Some((*packet.0).stream_index) == audio_stream_index {
                    let input_audio_stream = *(*input_context.0)
                        .streams
                        .add((*packet.0).stream_index as usize);
                    let output_audio_stream = output_audio_stream.ok_or_else(|| {
                        SdkError::file_operation("copied audio output stream is missing")
                    })?;
                    if input_audio_stream.is_null() || output_audio_stream.is_null() {
                        av_packet_unref(packet.0);
                        continue;
                    }
                    if should_skip_packet_for_window(
                        packet.0,
                        (*input_audio_stream).time_base,
                        start_ms,
                        duration_ms,
                    ) {
                        av_packet_unref(packet.0);
                        continue;
                    }
                    av_packet_rescale_ts(
                        packet.0,
                        (*input_audio_stream).time_base,
                        (*output_audio_stream).time_base,
                    );
                    if start_ms > 0 {
                        shift_packet_timestamp_to_trim_start(
                            packet.0,
                            (*output_audio_stream).time_base,
                            TrimWindow {
                                start_ms,
                                duration_ms,
                            },
                        )?;
                    }
                    (*packet.0).stream_index = (*output_audio_stream).index;
                    check_ffmpeg(
                        av_interleaved_write_frame(output_context.context, packet.0),
                        "write copied audio packet",
                    )?;
                    packets_written += 1;
                    audio_packets_written += 1;
                    continue;
                }
                av_packet_unref(packet.0);
                continue;
            }
            let send = avcodec_send_packet(decoder_context.0, packet.0);
            av_packet_unref(packet.0);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send media packet to decoder", send));
            }
            receive_and_encode_video_frames(
                decoder_context.0,
                encoder_context.0,
                output_context.context,
                output_stream,
                decoded_frame.0,
                scaled_frame.0,
                rotated_frame
                    .as_ref()
                    .map(|frame| frame.0)
                    .unwrap_or(ptr::null_mut()),
                encoded_packet.0,
                sws.0,
                rotation_mode,
                video_overlay.as_ref(),
                (*input_stream).time_base,
                start_ms,
                duration_ms,
                &mut frames_encoded,
                &mut packets_written,
                &mut progress,
                cancellation_token,
            )?;
        }

        ensure_not_cancelled(cancellation_token)?;
        let drain_decoder = avcodec_send_packet(decoder_context.0, ptr::null());
        if drain_decoder < 0 && drain_decoder != AVERROR_EOF {
            return Err(ffmpeg_error("drain media video decoder", drain_decoder));
        }
        receive_and_encode_video_frames(
            decoder_context.0,
            encoder_context.0,
            output_context.context,
            output_stream,
            decoded_frame.0,
            scaled_frame.0,
            rotated_frame
                .as_ref()
                .map(|frame| frame.0)
                .unwrap_or(ptr::null_mut()),
            encoded_packet.0,
            sws.0,
            rotation_mode,
            video_overlay.as_ref(),
            (*input_stream).time_base,
            start_ms,
            duration_ms,
            &mut frames_encoded,
            &mut packets_written,
            &mut progress,
            cancellation_token,
        )?;

        let drain_encoder = avcodec_send_frame(encoder_context.0, ptr::null());
        if drain_encoder < 0 && drain_encoder != AVERROR_EOF {
            return Err(ffmpeg_error("drain video encoder", drain_encoder));
        }
        drain_encoded_packets(
            encoder_context.0,
            output_context.context,
            output_stream,
            encoded_packet.0,
            &mut packets_written,
        )?;

        check_ffmpeg(
            av_write_trailer(output_context.context),
            "write encoded video output trailer",
        )?;
        drop(output_context);

        if frames_encoded == 0 {
            return Err(SdkError::file_operation(
                "ffmpeg encoded no frames for video export",
            ));
        }
        progress.finish();
        let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
        if task.codec_id == AV_CODEC_ID_H264 {
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "op": task.op,
            "input": {
                "local_path": source_path.to_string_lossy(),
            },
            "output": {
                "local_path": output_path.to_string_lossy(),
                "container": task.container,
                "size_bytes": metadata.len(),
            },
            "video_codec": task.codec_name,
            "requested_video_encoder": task.requested_encoder_name.unwrap_or(task.codec_name),
            "selected_video_encoder": selected_video_encoder,
            "audio_codec": if copy_audio {
                serde_json::Value::String("copy".to_string())
            } else {
                serde_json::Value::Null
            },
            "width": target_width,
            "height": target_height,
            "input_rotation_degrees": input_rotation_degrees,
            "rotation_normalized": rotation_mode != RotationMode::None,
            "overlay": video_overlay.as_ref().map(video_overlay_result_json),
            "frames_encoded": frames_encoded,
            "audio_packets_written": audio_packets_written,
            "packets_written": packets_written,
            "source_copied": false,
            "skipped_reencode": false,
        })
        .to_string())
    }
}

fn find_video_encoder(task: VideoEncodeTask) -> SdkResult<*const AVCodec> {
    if let Some(requested) = task.requested_encoder_name {
        if requested == "libx264" {
            let name = CString::new(requested).map_err(|_| {
                SdkError::invalid_input("requested video encoder contains interior nul byte")
            })?;
            let encoder = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
            if encoder.is_null() {
                return Err(SdkError::file_operation(format!(
                    "UnsupportedCodec: ffmpeg linked library does not provide requested video encoder: {requested}"
                )));
            }
            return Ok(encoder);
        }
    }
    if task.selected_encoder_name == "h264_videotoolbox" {
        let name = CString::new(task.selected_encoder_name).map_err(|_| {
            SdkError::invalid_input("selected video encoder contains interior nul byte")
        })?;
        let encoder = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        if !encoder.is_null() {
            return Ok(encoder);
        }
    }
    if task.selected_encoder_name == "libvpx-vp9" {
        let name = CString::new(task.selected_encoder_name).map_err(|_| {
            SdkError::invalid_input("selected video encoder contains interior nul byte")
        })?;
        let encoder = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
        if encoder.is_null() {
            return Err(SdkError::file_operation(task.missing_encoder_message));
        }
        return Ok(encoder);
    }
    Ok(unsafe { avcodec_find_encoder(task.codec_id) })
}

fn export_audio_pcm_wav(
    op: &str,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    ensure_not_cancelled(cancellation_token)?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(map_io_error)?;
    }

    let source = path_to_cstring(source_path, "media input")?;
    let duration_ms = json_i64_option(options, "duration_ms")?;
    let start_ms = json_i64_option(options, "start_ms")?.unwrap_or(0);

    unsafe {
        let mut input_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut input_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open audio input",
        )?;
        let input_context = FormatContext(input_context);
        check_ffmpeg(
            avformat_find_stream_info(input_context.0, ptr::null_mut()),
            "read audio stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index =
            av_find_best_stream(input_context.0, AVMEDIA_TYPE_AUDIO, -1, -1, &mut decoder, 0);
        if stream_index < 0 {
            return Err(ffmpeg_error("find media audio stream", stream_index));
        }
        if decoder.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg did not return an audio decoder",
            ));
        }
        let input_stream = *(*input_context.0).streams.add(stream_index as usize);
        if input_stream.is_null() || (*input_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found media audio stream without codec parameters",
            ));
        }
        let input_params = (*input_stream).codecpar;
        let decoder_context = CodecContext::new(decoder)?;
        check_ffmpeg(
            avcodec_parameters_to_context(decoder_context.0, input_params),
            "copy media audio decoder parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(decoder_context.0, decoder, ptr::null_mut()),
            "open media audio decoder",
        )?;

        let channels = audio_channel_count(input_params)?;
        let sample_rate = audio_sample_rate(input_params)?;
        let mut input_layout = audio_channel_layout(input_params, channels)?;
        let mut output_layout = ChannelLayoutGuard::default_for_channels(channels)?;
        let mut swr = ptr::null_mut();
        check_ffmpeg(
            swr_alloc_set_opts2(
                &mut swr,
                output_layout.as_mut_ptr(),
                AV_SAMPLE_FMT_S16,
                sample_rate,
                input_layout.as_mut_ptr(),
                (*input_params).format,
                sample_rate,
                0,
                ptr::null_mut(),
            ),
            "allocate audio resampler",
        )?;
        let swr = SwrContextGuard(swr);
        if swr.0.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null audio resampler",
            ));
        }
        check_ffmpeg(swr_init(swr.0), "initialize audio resampler")?;

        let packet = Packet::new()?;
        let decoded_frame = Frame::new()?;
        let mut pcm = Vec::new();
        let mut samples_written = 0_u64;
        loop {
            ensure_not_cancelled(cancellation_token)?;
            let read = av_read_frame(input_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read media audio packet", read));
            }
            if (*packet.0).stream_index != stream_index {
                av_packet_unref(packet.0);
                continue;
            }
            let send = avcodec_send_packet(decoder_context.0, packet.0);
            av_packet_unref(packet.0);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send media packet to audio decoder", send));
            }
            receive_and_resample_audio_frames(
                decoder_context.0,
                swr.0,
                decoded_frame.0,
                (*input_stream).time_base,
                start_ms,
                duration_ms,
                channels,
                sample_rate,
                &mut pcm,
                &mut samples_written,
                cancellation_token,
            )?;
        }

        ensure_not_cancelled(cancellation_token)?;
        let drain_decoder = avcodec_send_packet(decoder_context.0, ptr::null());
        if drain_decoder < 0 && drain_decoder != AVERROR_EOF {
            return Err(ffmpeg_error("drain media audio decoder", drain_decoder));
        }
        receive_and_resample_audio_frames(
            decoder_context.0,
            swr.0,
            decoded_frame.0,
            (*input_stream).time_base,
            start_ms,
            duration_ms,
            channels,
            sample_rate,
            &mut pcm,
            &mut samples_written,
            cancellation_token,
        )?;

        if samples_written == 0 {
            return Err(SdkError::file_operation(
                "ffmpeg decoded no audio samples for audio transcode",
            ));
        }
        write_wav_pcm_s16(output_path, channels, sample_rate, &pcm)?;
        let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "op": op,
            "input": {
                "local_path": source_path.to_string_lossy(),
            },
            "output": {
                "local_path": output_path.to_string_lossy(),
                "container": "wav",
                "size_bytes": metadata.len(),
            },
            "video_codec": serde_json::Value::Null,
            "audio_codec": "pcm_s16le",
            "sample_rate": sample_rate,
            "channels": channels,
            "samples_written": samples_written,
            "start_ms": start_ms,
            "duration_ms": duration_ms,
        })
        .to_string())
    }
}

fn export_audio_aac_mp4(
    op: &str,
    source_path: &Path,
    output_path: &Path,
    options: &serde_json::Value,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<String> {
    ensure_not_cancelled(cancellation_token)?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    if output_path.exists() {
        std::fs::remove_file(output_path).map_err(map_io_error)?;
    }

    let source = path_to_cstring(source_path, "media input")?;
    let output = path_to_cstring(output_path, "media output")?;
    let format_name = CString::new("mp4")
        .map_err(|_| SdkError::file_operation("media output format contains interior nul byte"))?;
    let duration_ms = json_i64_option(options, "duration_ms")?;
    let start_ms = json_i64_option(options, "start_ms")?.unwrap_or(0);
    let gain_envelope = AudioGainEnvelope::from_options(options, duration_ms)?;

    unsafe {
        let mut input_context = ptr::null_mut();
        check_ffmpeg(
            avformat_open_input(
                &mut input_context,
                source.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
            ),
            "open audio input",
        )?;
        let input_context = FormatContext(input_context);
        check_ffmpeg(
            avformat_find_stream_info(input_context.0, ptr::null_mut()),
            "read audio stream info",
        )?;

        let mut decoder = ptr::null();
        let stream_index =
            av_find_best_stream(input_context.0, AVMEDIA_TYPE_AUDIO, -1, -1, &mut decoder, 0);
        if stream_index < 0 {
            return Err(ffmpeg_error("find media audio stream", stream_index));
        }
        if decoder.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg did not return an audio decoder",
            ));
        }
        let input_stream = *(*input_context.0).streams.add(stream_index as usize);
        if input_stream.is_null() || (*input_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg found media audio stream without codec parameters",
            ));
        }
        let input_params = (*input_stream).codecpar;
        let decoder_context = CodecContext::new(decoder)?;
        check_ffmpeg(
            avcodec_parameters_to_context(decoder_context.0, input_params),
            "copy media audio decoder parameters",
        )?;
        check_ffmpeg(
            avcodec_open2(decoder_context.0, decoder, ptr::null_mut()),
            "open media audio decoder",
        )?;

        let encoder = avcodec_find_encoder(AV_CODEC_ID_AAC);
        if encoder.is_null() {
            return Err(SdkError::file_operation(
                "UnsupportedCodec: ffmpeg linked library does not provide an AAC encoder",
            ));
        }
        let channels = audio_channel_count(input_params)?;
        let sample_rate = audio_sample_rate(input_params)?;
        let mut input_layout = audio_channel_layout(input_params, channels)?;
        let mut output_layout = ChannelLayoutGuard::default_for_channels(channels)?;

        let encoder_context = CodecContext::new(encoder)?;
        (*encoder_context.0).codec_type = AVMEDIA_TYPE_AUDIO;
        (*encoder_context.0).codec_id = AV_CODEC_ID_AAC;
        (*encoder_context.0).time_base = AVRational {
            num: 1,
            den: sample_rate,
        };
        (*encoder_context.0).bit_rate =
            json_i64_option(options, "audio_bitrate")?.unwrap_or(128_000);
        (*encoder_context.0).sample_fmt = AV_SAMPLE_FMT_FLTP;
        (*encoder_context.0).sample_rate = sample_rate;
        (*encoder_context.0).channels = channels;
        set_avoption_channel_layout(
            encoder_context.0 as *mut c_void,
            "ch_layout",
            output_layout.as_mut_ptr(),
        )?;

        let mut output_context = ptr::null_mut();
        check_ffmpeg(
            avformat_alloc_output_context2(
                &mut output_context,
                ptr::null(),
                format_name.as_ptr(),
                output.as_ptr(),
            ),
            "allocate AAC output context",
        )?;
        if output_context.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null AAC output context",
            ));
        }
        let mut output_context = OutputFormatContext::new(output_context);
        if !(*output_context.context).oformat.is_null()
            && (*(*output_context.context).oformat).flags & AVFMT_GLOBALHEADER != 0
        {
            (*encoder_context.0).flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
        }
        check_ffmpeg(
            avcodec_open2(encoder_context.0, encoder, ptr::null_mut()),
            "open AAC encoder",
        )?;

        let output_stream = avformat_new_stream(output_context.context, ptr::null());
        if output_stream.is_null() || (*output_stream).codecpar.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not create AAC output stream",
            ));
        }
        (*output_stream).time_base = (*encoder_context.0).time_base;
        check_ffmpeg(
            avcodec_parameters_from_context((*output_stream).codecpar, encoder_context.0),
            "copy AAC encoder parameters",
        )?;

        let oformat = (*output_context.context).oformat;
        if oformat.is_null() {
            return Err(SdkError::file_operation("ffmpeg AAC output has no muxer"));
        }
        if (*oformat).flags & AVFMT_NOFILE == 0 {
            check_ffmpeg(
                avio_open(
                    &mut (*output_context.context).pb,
                    output.as_ptr(),
                    AVIO_FLAG_WRITE,
                ),
                "open AAC output io",
            )?;
            output_context.mark_io_open();
        }
        let mut header_options = HeaderOptions::new();
        header_options.set("movflags", "faststart")?;
        check_ffmpeg(
            avformat_write_header(output_context.context, header_options.as_mut_ptr()),
            "write AAC output header",
        )?;

        let mut swr = ptr::null_mut();
        check_ffmpeg(
            swr_alloc_set_opts2(
                &mut swr,
                output_layout.as_mut_ptr(),
                AV_SAMPLE_FMT_FLTP,
                sample_rate,
                input_layout.as_mut_ptr(),
                (*input_params).format,
                sample_rate,
                0,
                ptr::null_mut(),
            ),
            "allocate AAC audio resampler",
        )?;
        let swr = SwrContextGuard(swr);
        if swr.0.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null AAC audio resampler",
            ));
        }
        check_ffmpeg(swr_init(swr.0), "initialize AAC audio resampler")?;

        let encoder_frame_size = 1024;
        let fifo = AudioFifo::new(AV_SAMPLE_FMT_FLTP, channels, encoder_frame_size)?;
        let packet = Packet::new()?;
        let encoded_packet = Packet::new()?;
        let decoded_frame = Frame::new()?;
        let mut samples_written = 0_u64;
        let mut audio_packets_written = 0_u64;
        loop {
            ensure_not_cancelled(cancellation_token)?;
            let read = av_read_frame(input_context.0, packet.0);
            if read == AVERROR_EOF {
                break;
            }
            if read < 0 {
                return Err(ffmpeg_error("read media audio packet", read));
            }
            if (*packet.0).stream_index != stream_index {
                av_packet_unref(packet.0);
                continue;
            }
            let send = avcodec_send_packet(decoder_context.0, packet.0);
            av_packet_unref(packet.0);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send media packet to AAC decoder", send));
            }
            receive_resample_and_encode_aac_frames(
                decoder_context.0,
                encoder_context.0,
                output_context.context,
                output_stream,
                swr.0,
                fifo.0,
                decoded_frame.0,
                encoded_packet.0,
                (*input_stream).time_base,
                start_ms,
                duration_ms,
                channels,
                sample_rate,
                encoder_frame_size,
                gain_envelope,
                &mut samples_written,
                &mut audio_packets_written,
                cancellation_token,
            )?;
        }

        ensure_not_cancelled(cancellation_token)?;
        let drain_decoder = avcodec_send_packet(decoder_context.0, ptr::null());
        if drain_decoder < 0 && drain_decoder != AVERROR_EOF {
            return Err(ffmpeg_error("drain media AAC decoder", drain_decoder));
        }
        receive_resample_and_encode_aac_frames(
            decoder_context.0,
            encoder_context.0,
            output_context.context,
            output_stream,
            swr.0,
            fifo.0,
            decoded_frame.0,
            encoded_packet.0,
            (*input_stream).time_base,
            start_ms,
            duration_ms,
            channels,
            sample_rate,
            encoder_frame_size,
            gain_envelope,
            &mut samples_written,
            &mut audio_packets_written,
            cancellation_token,
        )?;
        flush_audio_fifo_to_encoder(
            fifo.0,
            encoder_context.0,
            output_context.context,
            output_stream,
            encoded_packet.0,
            channels,
            sample_rate,
            encoder_frame_size,
            &mut samples_written,
            &mut audio_packets_written,
        )?;

        let drain_encoder = avcodec_send_frame(encoder_context.0, ptr::null());
        if drain_encoder < 0 && drain_encoder != AVERROR_EOF {
            return Err(ffmpeg_error("drain AAC encoder", drain_encoder));
        }
        drain_encoded_audio_packets(
            encoder_context.0,
            output_context.context,
            output_stream,
            encoded_packet.0,
            &mut audio_packets_written,
        )?;

        check_ffmpeg(
            av_write_trailer(output_context.context),
            "write AAC output trailer",
        )?;
        drop(output_context);

        if audio_packets_written == 0 {
            return Err(SdkError::file_operation(
                "ffmpeg encoded no AAC packets for audio transcode",
            ));
        }
        let metadata = std::fs::metadata(output_path).map_err(map_io_error)?;
        Ok(serde_json::json!({
            "engine": "ffmpeg-linked",
            "op": op,
            "input": {
                "local_path": source_path.to_string_lossy(),
            },
            "output": {
                "local_path": output_path.to_string_lossy(),
                "container": "mp4",
                "size_bytes": metadata.len(),
            },
            "video_codec": serde_json::Value::Null,
            "audio_codec": "aac",
            "sample_rate": sample_rate,
            "channels": channels,
            "samples_written": samples_written,
            "audio_packets_written": audio_packets_written,
            "start_ms": start_ms,
            "duration_ms": duration_ms,
            "volume": gain_envelope.volume,
            "fade_in_ms": gain_envelope.fade_in_ms,
            "fade_out_ms": gain_envelope.fade_out_ms,
        })
        .to_string())
    }
}

fn selected_h264_encoder_name(options: &serde_json::Value) -> &'static str {
    match json_string_option(options, "video_codec") {
        Some("libx264") => "libx264",
        _ if has_named_encoder("h264_videotoolbox") => "h264_videotoolbox",
        _ => "h264",
    }
}

fn validate_video_encode_task_options(
    task: VideoEncodeTask,
    options: &serde_json::Value,
) -> SdkResult<()> {
    if let Some(container) = json_string_option(options, "container") {
        let normalized = normalize_container_extension(container)?;
        if normalized != task.container {
            return Err(SdkError::invalid_input(format!(
                "media op '{}' with {} encoder requires container={}; requested container={normalized}",
                task.op, task.codec_name, task.container
            )));
        }
    }
    Ok(())
}

fn resolve_video_dimensions(
    options: &serde_json::Value,
    source_width: c_int,
    source_height: c_int,
    swap_source_dimensions: bool,
) -> SdkResult<(c_int, c_int)> {
    if source_width <= 0 || source_height <= 0 {
        return Err(SdkError::file_operation(format!(
            "source video has invalid size: {source_width}x{source_height}"
        )));
    }
    let (display_width, display_height) = if swap_source_dimensions {
        (source_height, source_width)
    } else {
        (source_width, source_height)
    };
    let requested_width = json_i64_option(options, "width")?;
    let requested_height = json_i64_option(options, "height")?;
    match (requested_width, requested_height) {
        (Some(width), Some(height)) => Ok((even_dimension(width)?, even_dimension(height)?)),
        (Some(width), None) => {
            let width = even_dimension(width)?;
            let height = scale_dimension(width, display_width, display_height)?;
            Ok((width, height))
        }
        (None, Some(height)) => {
            let height = even_dimension(height)?;
            let width = scale_dimension(height, display_height, display_width)?;
            Ok((width, height))
        }
        (None, None) => match VideoResolutionPreset::parse_json(options)?
            .or(VideoResolutionPreset::parse_max_bounds_json(options)?)
        {
            Some(preset) => fit_dimensions_to_bounds(
                display_width,
                display_height,
                preset.max_width,
                preset.max_height,
            ),
            None => Ok((
                even_dimension(i64::from(display_width))?,
                even_dimension(i64::from(display_height))?,
            )),
        },
    }
}

struct VideoResolutionPreset {
    max_width: c_int,
    max_height: c_int,
}

impl VideoResolutionPreset {
    fn parse_json(options: &serde_json::Value) -> SdkResult<Option<Self>> {
        let value = match options
            .get("resolution_preset")
            .and_then(|value| value.as_str())
        {
            Some(value) if !value.trim().is_empty() => value,
            _ => return Ok(None),
        };
        match value.trim().to_ascii_lowercase().as_str() {
            "240p" => Ok(Some(Self {
                max_width: 426,
                max_height: 240,
            })),
            "360p" => Ok(Some(Self {
                max_width: 640,
                max_height: 360,
            })),
            "480p" => Ok(Some(Self {
                max_width: 854,
                max_height: 480,
            })),
            "720p" => Ok(Some(Self {
                max_width: 1280,
                max_height: 720,
            })),
            "1080p" => Ok(Some(Self {
                max_width: 1920,
                max_height: 1080,
            })),
            _ => Err(SdkError::invalid_input(format!(
                "unsupported media resolution_preset: {value}"
            ))),
        }
    }

    fn parse_max_bounds_json(options: &serde_json::Value) -> SdkResult<Option<Self>> {
        let max_width = json_i64_option(options, "max_width")?;
        let max_height = json_i64_option(options, "max_height")?;
        match (max_width, max_height) {
            (Some(max_width), Some(max_height)) => Ok(Some(Self {
                max_width: even_dimension(max_width)?,
                max_height: even_dimension(max_height)?,
            })),
            (None, None) => Ok(None),
            _ => Err(SdkError::invalid_input(
                "media max_width and max_height must be provided together",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VideoQualityPreset {
    VeryHigh,
    High,
    Medium,
    Low,
    VeryLow,
}

impl VideoQualityPreset {
    fn parse_json(options: &serde_json::Value) -> SdkResult<Self> {
        match options
            .get("quality")
            .and_then(|value| value.as_str())
            .unwrap_or("medium")
        {
            "very_high" => Ok(Self::VeryHigh),
            "high" => Ok(Self::High),
            "medium" => Ok(Self::Medium),
            "low" => Ok(Self::Low),
            "very_low" => Ok(Self::VeryLow),
            value => Err(SdkError::invalid_input(format!(
                "unsupported media quality: {value}"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QualityCopyDecision {
    Encode,
    CopySource(&'static str),
}

fn target_bitrate_for_quality(quality: VideoQualityPreset) -> i64 {
    match quality {
        VideoQualityPreset::VeryHigh => 8_000_000,
        VideoQualityPreset::High => 5_000_000,
        VideoQualityPreset::Medium => 2_500_000,
        VideoQualityPreset::Low => 1_200_000,
        VideoQualityPreset::VeryLow => 600_000,
    }
}

fn should_copy_source_for_selected_quality(
    options: &serde_json::Value,
    source_bitrate: Option<i64>,
    source_width: c_int,
    source_height: c_int,
) -> SdkResult<QualityCopyDecision> {
    if options
        .get("is_min_bitrate_check_enabled")
        .and_then(|value| value.as_bool())
        == Some(false)
    {
        return Ok(QualityCopyDecision::Encode);
    }
    if let Some(preset) = VideoResolutionPreset::parse_json(options)?
        .or(VideoResolutionPreset::parse_max_bounds_json(options)?)
    {
        if source_width <= preset.max_width && source_height <= preset.max_height {
            return Ok(QualityCopyDecision::CopySource(
                "source_quality_below_target",
            ));
        }
    }
    let target_bitrate = match json_i64_option(options, "video_bitrate")? {
        Some(value) => value,
        None => match json_i64_option(options, "video_bitrate_bps")? {
            Some(value) => value,
            None => target_bitrate_for_quality(VideoQualityPreset::parse_json(options)?),
        },
    };
    if let Some(source_bitrate) = source_bitrate {
        if source_bitrate > 0 && source_bitrate <= target_bitrate {
            return Ok(QualityCopyDecision::CopySource(
                "source_quality_below_target",
            ));
        }
    }
    Ok(QualityCopyDecision::Encode)
}

fn fit_dimensions_to_bounds(
    source_width: c_int,
    source_height: c_int,
    max_width: c_int,
    max_height: c_int,
) -> SdkResult<(c_int, c_int)> {
    if max_width <= 0 || max_height <= 0 {
        return Err(SdkError::invalid_input(
            "media video resolution preset bounds must be positive",
        ));
    }
    if source_width <= max_width && source_height <= max_height {
        return Ok((
            even_dimension(i64::from(source_width))?,
            even_dimension(i64::from(source_height))?,
        ));
    }
    let by_width = (
        even_dimension(i64::from(max_width))?,
        even_dimension(
            i64::from(max_width)
                .checked_mul(i64::from(source_height))
                .ok_or_else(|| SdkError::invalid_input("media video dimension overflow"))?
                .checked_div(i64::from(source_width))
                .ok_or_else(|| SdkError::invalid_input("media video dimension divide by zero"))?,
        )?,
    );
    let by_height = (
        even_dimension(
            i64::from(max_height)
                .checked_mul(i64::from(source_width))
                .ok_or_else(|| SdkError::invalid_input("media video dimension overflow"))?
                .checked_div(i64::from(source_height))
                .ok_or_else(|| SdkError::invalid_input("media video dimension divide by zero"))?,
        )?,
        even_dimension(i64::from(max_height))?,
    );
    let by_width_valid = by_width.0 <= max_width && by_width.1 <= max_height;
    let by_height_valid = by_height.0 <= max_width && by_height.1 <= max_height;
    match (by_width_valid, by_height_valid) {
        (true, true) => {
            let by_width_area = i64::from(by_width.0) * i64::from(by_width.1);
            let by_height_area = i64::from(by_height.0) * i64::from(by_height.1);
            if by_height_area > by_width_area {
                Ok(by_height)
            } else {
                Ok(by_width)
            }
        }
        (true, false) => Ok(by_width),
        (false, true) => Ok(by_height),
        (false, false) => Err(SdkError::invalid_input(format!(
            "media video cannot fit source {source_width}x{source_height} into bounds {max_width}x{max_height}"
        ))),
    }
}

fn scale_dimension(
    target_known: c_int,
    source_known: c_int,
    source_other: c_int,
) -> SdkResult<c_int> {
    let scaled = i64::from(target_known)
        .checked_mul(i64::from(source_other))
        .ok_or_else(|| SdkError::invalid_input("media video dimension overflow"))?
        .checked_div(i64::from(source_known))
        .ok_or_else(|| SdkError::invalid_input("media video dimension divide by zero"))?;
    even_dimension(scaled)
}

fn even_dimension(value: i64) -> SdkResult<c_int> {
    if !(2..=7680).contains(&value) {
        return Err(SdkError::invalid_input(format!(
            "media video dimension out of range: {value}"
        )));
    }
    let mut value = c_int::try_from(value)
        .map_err(|_| SdkError::invalid_input("media video dimension overflow"))?;
    if value % 2 != 0 {
        value -= 1;
    }
    Ok(value.max(2))
}

#[cfg(test)]
mod tests {
    use super::{
        decode_webm_frame_sequence_rgba, resolve_video_dimensions, rotated_rgba_sample_offset,
        should_copy_source_for_selected_quality, target_bitrate_for_quality, QualityCopyDecision,
        VideoQualityPreset,
    };

    #[test]
    fn should_preserve_straight_rgba_when_decoding_transparent_webm() {
        let output = tempfile::tempdir().unwrap();
        for filename in ["alpha-vp8.webm", "alpha-vp9.webm"] {
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/media")
                .join(filename);
            let decoded = output.path().join(filename);

            let (_, frames) = decode_webm_frame_sequence_rgba(&source, &decoded, 2).unwrap();

            assert_eq!(frames.len(), 2, "{filename}");
            for (frame, expected) in frames.iter().zip([[88, 36, 156, 128], [38, 142, 78, 128]]) {
                assert_eq!((frame.width, frame.height), (16, 16), "{filename}");
                let rgba = std::fs::read(decoded.join(&frame.filename)).unwrap();
                let left = (8 * 16 + 2) * 4;
                let right = (8 * 16 + 12) * 4;
                assert!(rgba[left + 3] <= 4, "{filename} lost its transparent area");
                let color = &rgba[right..right + 4];
                assert!(
                    color
                        .iter()
                        .zip(expected)
                        .all(|(&actual, want)| actual.abs_diff(want) <= 10),
                    "{filename} expected straight RGBA {expected:?}, got {color:?}",
                );
            }
        }
    }

    #[test]
    fn resolution_preset_limits_video_to_named_max_bounds() {
        let options = serde_json::json!({"resolution_preset": "720p"});

        let (width, height) = resolve_video_dimensions(&options, 2160, 3840, false).unwrap();

        assert_eq!((width, height), (404, 720));
    }

    #[test]
    fn resolution_preset_accepts_named_phone_output_ladder() {
        for (preset, expected) in [
            ("240P", (426, 240)),
            ("360p", (640, 360)),
            ("480P", (854, 480)),
            ("720p", (1280, 720)),
            ("1080P", (1920, 1080)),
        ] {
            let options = serde_json::json!({"resolution_preset": preset});

            let dimensions = resolve_video_dimensions(&options, 1920, 1080, false).unwrap();

            assert_eq!(dimensions, expected, "preset={preset}");
        }
    }

    #[test]
    fn max_width_and_max_height_aliases_limit_video_bounds() {
        let options = serde_json::json!({
            "max_width": 720,
            "max_height": 720
        });

        let (width, height) = resolve_video_dimensions(&options, 1920, 1080, false).unwrap();

        assert_eq!((width, height), (720, 404));
    }

    #[test]
    fn resolution_preset_does_not_upscale_smaller_sources() {
        let options = serde_json::json!({"resolution_preset": "1080p"});

        let (width, height) = resolve_video_dimensions(&options, 320, 180, false).unwrap();

        assert_eq!((width, height), (320, 180));
    }

    #[test]
    fn explicit_dimensions_take_priority_over_resolution_preset() {
        let options = serde_json::json!({
            "width": 160,
            "height": 90,
            "resolution_preset": "1080p"
        });

        let (width, height) = resolve_video_dimensions(&options, 2160, 3840, false).unwrap();

        assert_eq!((width, height), (160, 90));
    }

    #[test]
    fn overlay_rotation_changes_rgba_sampling_direction() {
        let no_rotation = rotated_rgba_sample_offset(0, 0, 3, 3, 3, 3, 0.0)
            .unwrap()
            .expect("sample without rotation");
        let rotated = rotated_rgba_sample_offset(0, 0, 3, 3, 3, 3, 90.0)
            .unwrap()
            .expect("sample with rotation");

        assert_eq!(no_rotation, 0);
        assert_eq!(rotated, 24);
    }

    #[test]
    fn quality_policy_copies_when_source_quality_is_below_selected_target() {
        let options = serde_json::json!({
            "quality": "high",
            "resolution_preset": "720p"
        });

        let decision =
            should_copy_source_for_selected_quality(&options, Some(1_500_000), 640, 360).unwrap();

        assert_eq!(
            decision,
            QualityCopyDecision::CopySource("source_quality_below_target")
        );
    }

    #[test]
    fn quality_policy_encodes_when_target_can_reduce_quality() {
        let options = serde_json::json!({
            "quality": "medium",
            "resolution_preset": "480p"
        });

        let decision =
            should_copy_source_for_selected_quality(&options, Some(8_000_000), 1920, 1080).unwrap();

        assert_eq!(decision, QualityCopyDecision::Encode);
    }

    #[test]
    fn quality_preset_maps_to_stable_target_bitrate() {
        assert_eq!(
            target_bitrate_for_quality(VideoQualityPreset::VeryHigh),
            8_000_000
        );
        assert_eq!(
            target_bitrate_for_quality(VideoQualityPreset::High),
            5_000_000
        );
        assert_eq!(
            target_bitrate_for_quality(VideoQualityPreset::Medium),
            2_500_000
        );
        assert_eq!(
            target_bitrate_for_quality(VideoQualityPreset::Low),
            1_200_000
        );
        assert_eq!(
            target_bitrate_for_quality(VideoQualityPreset::VeryLow),
            600_000
        );
    }
}

unsafe fn encoder_time_base_from_stream(input_stream: *mut AVStream) -> AVRational {
    if !input_stream.is_null() {
        let frame_rate = (*input_stream).avg_frame_rate;
        if frame_rate.num > 0 && frame_rate.den > 0 {
            return AVRational {
                num: frame_rate.den,
                den: frame_rate.num,
            };
        }
        let frame_rate = (*input_stream).r_frame_rate;
        if frame_rate.num > 0 && frame_rate.den > 0 {
            return AVRational {
                num: frame_rate.den,
                den: frame_rate.num,
            };
        }
    }
    AVRational { num: 1, den: 30 }
}

unsafe fn open_video_encoder_with_retry(
    encoder_context: *mut AVCodecContext,
    encoder: *const AVCodec,
    options: *mut *mut AVDictionary,
    selected_encoder_name: &str,
) -> c_int {
    let attempts = if selected_encoder_name == "h264_videotoolbox" {
        4
    } else {
        1
    };
    let mut last = 0;
    for attempt in 0..attempts {
        last = avcodec_open2(encoder_context, encoder, options);
        if last >= 0 {
            return last;
        }
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    last
}

unsafe fn receive_and_encode_video_frames(
    decoder_context: *mut AVCodecContext,
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    decoded_frame: *mut AVFrame,
    scaled_frame: *mut AVFrame,
    rotated_frame: *mut AVFrame,
    encoded_packet: *mut AVPacket,
    sws: *mut SwsContext,
    rotation_mode: RotationMode,
    video_overlay: Option<&VideoOverlay<'_>>,
    input_time_base: AVRational,
    start_ms: i64,
    duration_ms: Option<i64>,
    frames_encoded: &mut u64,
    packets_written: &mut u64,
    progress: &mut MediaTaskProgressReporter<'_>,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<()> {
    loop {
        ensure_not_cancelled(cancellation_token)?;
        let receive = avcodec_receive_frame(decoder_context, decoded_frame);
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        if receive < 0 {
            return Err(ffmpeg_error("receive decoded media frame", receive));
        }
        let frame_timestamp_ms = frame_timestamp_ms(decoded_frame, input_time_base);
        if frame_timestamp_ms.is_some_and(|timestamp| timestamp < start_ms) {
            av_frame_unref(decoded_frame);
            continue;
        }
        if duration_ms
            .and_then(|duration| start_ms.checked_add(duration))
            .zip(frame_timestamp_ms)
            .is_some_and(|(end_ms, timestamp)| timestamp > end_ms)
        {
            av_frame_unref(decoded_frame);
            return Ok(());
        }
        check_ffmpeg(
            av_frame_make_writable(scaled_frame),
            "make scaled video frame writable",
        )?;
        let src_data = (*decoded_frame).data.map(|data| data as *const u8);
        let scaled = sws_scale(
            sws,
            src_data.as_ptr(),
            (*decoded_frame).linesize.as_ptr(),
            0,
            (*decoder_context).height,
            (*scaled_frame).data.as_mut_ptr(),
            (*scaled_frame).linesize.as_ptr(),
        );
        if scaled != (*scaled_frame).height {
            av_frame_unref(decoded_frame);
            return Err(SdkError::file_operation(format!(
                "ffmpeg scaled {scaled} rows for video export, expected {}",
                (*scaled_frame).height
            )));
        }
        let frame_to_encode = if rotation_mode == RotationMode::None {
            scaled_frame
        } else {
            if rotated_frame.is_null() {
                av_frame_unref(decoded_frame);
                return Err(SdkError::file_operation(
                    "rotation normalization frame buffer is missing",
                ));
            }
            check_ffmpeg(
                av_frame_make_writable(rotated_frame),
                "make rotated video frame writable",
            )?;
            rotate_yuv420_frame(scaled_frame, rotated_frame, rotation_mode)?;
            rotated_frame
        };
        if let Some(overlay) = video_overlay {
            overlay_on_yuv420_frame(frame_to_encode, overlay, *frames_encoded)?;
        }
        (*frame_to_encode).pts = i64::try_from(*frames_encoded)
            .map_err(|_| SdkError::file_operation("video frame counter overflow"))?;
        let send = avcodec_send_frame(encoder_context, frame_to_encode);
        av_frame_unref(decoded_frame);
        if send < 0 && send != AVERROR_EAGAIN {
            return Err(ffmpeg_error("send frame to video encoder", send));
        }
        *frames_encoded += 1;
        progress.report_frame_count(*frames_encoded);
        drain_encoded_packets(
            encoder_context,
            output_context,
            output_stream,
            encoded_packet,
            packets_written,
        )?;
    }
}

unsafe fn receive_and_resample_audio_frames(
    decoder_context: *mut AVCodecContext,
    swr: *mut SwrContext,
    decoded_frame: *mut AVFrame,
    input_time_base: AVRational,
    start_ms: i64,
    duration_ms: Option<i64>,
    channels: c_int,
    sample_rate: c_int,
    pcm: &mut Vec<u8>,
    samples_written: &mut u64,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<()> {
    loop {
        ensure_not_cancelled(cancellation_token)?;
        let receive = avcodec_receive_frame(decoder_context, decoded_frame);
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        if receive < 0 {
            return Err(ffmpeg_error("receive decoded audio frame", receive));
        }
        let frame_timestamp_ms = frame_timestamp_ms(decoded_frame, input_time_base);
        if frame_timestamp_ms.is_some_and(|timestamp| timestamp < start_ms) {
            av_frame_unref(decoded_frame);
            continue;
        }
        if duration_ms
            .and_then(|duration| start_ms.checked_add(duration))
            .zip(frame_timestamp_ms)
            .is_some_and(|(end_ms, timestamp)| timestamp > end_ms)
        {
            av_frame_unref(decoded_frame);
            return Ok(());
        }

        let input_samples = (*decoded_frame).nb_samples;
        if input_samples <= 0 {
            av_frame_unref(decoded_frame);
            continue;
        }
        let delay = swr_get_delay(swr, i64::from(sample_rate));
        let output_samples = i64::from(input_samples)
            .checked_add(delay)
            .ok_or_else(|| SdkError::file_operation("audio resample sample count overflow"))?;
        let output_samples = c_int::try_from(output_samples)
            .map_err(|_| SdkError::file_operation("audio resample sample count overflow"))?;
        let buffer = AudioSamplesBuffer::new(channels, output_samples, AV_SAMPLE_FMT_S16)?;
        let input_data = (*decoded_frame).extended_data as *mut *const u8;
        let converted = swr_convert(swr, buffer.data, output_samples, input_data, input_samples);
        av_frame_unref(decoded_frame);
        if converted < 0 {
            return Err(ffmpeg_error("resample decoded audio frame", converted));
        }
        if converted == 0 {
            continue;
        }

        let bytes = audio_pcm_s16_byte_len(channels, converted)?;
        let slice = std::slice::from_raw_parts(*buffer.data, bytes);
        pcm.extend_from_slice(slice);
        *samples_written = samples_written
            .checked_add(
                u64::try_from(converted).map_err(|_| {
                    SdkError::file_operation("audio converted sample count overflow")
                })?,
            )
            .ok_or_else(|| SdkError::file_operation("audio converted sample counter overflow"))?;
    }
}

unsafe fn receive_resample_and_encode_aac_frames(
    decoder_context: *mut AVCodecContext,
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    swr: *mut SwrContext,
    fifo: *mut AVAudioFifo,
    decoded_frame: *mut AVFrame,
    encoded_packet: *mut AVPacket,
    input_time_base: AVRational,
    start_ms: i64,
    duration_ms: Option<i64>,
    channels: c_int,
    sample_rate: c_int,
    encoder_frame_size: c_int,
    gain_envelope: AudioGainEnvelope,
    samples_written: &mut u64,
    audio_packets_written: &mut u64,
    cancellation_token: Option<&CancellationToken>,
) -> SdkResult<()> {
    loop {
        ensure_not_cancelled(cancellation_token)?;
        let receive = avcodec_receive_frame(decoder_context, decoded_frame);
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        if receive < 0 {
            return Err(ffmpeg_error("receive decoded AAC source frame", receive));
        }
        let frame_timestamp_ms = frame_timestamp_ms(decoded_frame, input_time_base);
        if frame_timestamp_ms.is_some_and(|timestamp| timestamp < start_ms) {
            av_frame_unref(decoded_frame);
            continue;
        }
        if duration_ms
            .and_then(|duration| start_ms.checked_add(duration))
            .zip(frame_timestamp_ms)
            .is_some_and(|(end_ms, timestamp)| timestamp > end_ms)
        {
            av_frame_unref(decoded_frame);
            return Ok(());
        }
        let input_samples = (*decoded_frame).nb_samples;
        if input_samples <= 0 {
            av_frame_unref(decoded_frame);
            continue;
        }
        let delay = swr_get_delay(swr, i64::from(sample_rate));
        let output_samples = i64::from(input_samples)
            .checked_add(delay)
            .ok_or_else(|| SdkError::file_operation("AAC resample sample count overflow"))?;
        let output_samples = c_int::try_from(output_samples)
            .map_err(|_| SdkError::file_operation("AAC resample sample count overflow"))?;
        let buffer = AudioSamplesBuffer::new(channels, output_samples, AV_SAMPLE_FMT_FLTP)?;
        let input_data = (*decoded_frame).extended_data as *mut *const u8;
        let converted = swr_convert(swr, buffer.data, output_samples, input_data, input_samples);
        av_frame_unref(decoded_frame);
        if converted < 0 {
            return Err(ffmpeg_error(
                "resample decoded audio frame for AAC",
                converted,
            ));
        }
        if converted == 0 {
            continue;
        }
        apply_audio_gain_envelope(
            buffer.data,
            channels,
            converted,
            sample_rate,
            *samples_written,
            gain_envelope,
        )?;
        let written = av_audio_fifo_write(fifo, buffer.data as *mut *mut c_void, converted);
        if written < 0 {
            return Err(ffmpeg_error("write AAC samples to fifo", written));
        }
        if written != converted {
            return Err(SdkError::file_operation(format!(
                "ffmpeg wrote {written} AAC samples to fifo, expected {converted}"
            )));
        }
        encode_audio_fifo_frames(
            fifo,
            encoder_context,
            output_context,
            output_stream,
            encoded_packet,
            channels,
            sample_rate,
            encoder_frame_size,
            false,
            samples_written,
            audio_packets_written,
        )?;
    }
}

unsafe fn flush_audio_fifo_to_encoder(
    fifo: *mut AVAudioFifo,
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    encoded_packet: *mut AVPacket,
    channels: c_int,
    sample_rate: c_int,
    encoder_frame_size: c_int,
    samples_written: &mut u64,
    audio_packets_written: &mut u64,
) -> SdkResult<()> {
    encode_audio_fifo_frames(
        fifo,
        encoder_context,
        output_context,
        output_stream,
        encoded_packet,
        channels,
        sample_rate,
        encoder_frame_size,
        true,
        samples_written,
        audio_packets_written,
    )
}

unsafe fn encode_audio_fifo_frames(
    fifo: *mut AVAudioFifo,
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    encoded_packet: *mut AVPacket,
    channels: c_int,
    sample_rate: c_int,
    encoder_frame_size: c_int,
    flush: bool,
    samples_written: &mut u64,
    audio_packets_written: &mut u64,
) -> SdkResult<()> {
    loop {
        let available = av_audio_fifo_size(fifo);
        if available < 0 {
            return Err(ffmpeg_error("read AAC fifo size", available));
        }
        if available == 0 || (!flush && available < encoder_frame_size) {
            return Ok(());
        }
        let frame_samples = if flush {
            available.min(encoder_frame_size)
        } else {
            encoder_frame_size
        };
        let frame = Frame::new()?;
        (*frame.0).nb_samples = frame_samples;
        (*frame.0).format = AV_SAMPLE_FMT_FLTP;
        (*frame.0).sample_rate = sample_rate;
        (*frame.0).channels = channels;
        av_channel_layout_default(&mut (*frame.0).ch_layout, channels);
        check_ffmpeg(av_frame_get_buffer(frame.0, 0), "allocate AAC frame buffer")?;
        let read = av_audio_fifo_read(
            fifo,
            (*frame.0).extended_data as *mut *mut c_void,
            frame_samples,
        );
        if read < 0 {
            return Err(ffmpeg_error("read AAC samples from fifo", read));
        }
        if read != frame_samples {
            return Err(SdkError::file_operation(format!(
                "ffmpeg read {read} AAC samples from fifo, expected {frame_samples}"
            )));
        }
        (*frame.0).pts = i64::try_from(*samples_written)
            .map_err(|_| SdkError::file_operation("AAC sample counter overflow"))?;
        let send = avcodec_send_frame(encoder_context, frame.0);
        if send < 0 && send != AVERROR_EAGAIN {
            return Err(ffmpeg_error("send frame to AAC encoder", send));
        }
        *samples_written = samples_written
            .checked_add(
                u64::try_from(frame_samples)
                    .map_err(|_| SdkError::file_operation("AAC frame sample count overflow"))?,
            )
            .ok_or_else(|| SdkError::file_operation("AAC sample counter overflow"))?;
        drain_encoded_audio_packets(
            encoder_context,
            output_context,
            output_stream,
            encoded_packet,
            audio_packets_written,
        )?;
    }
}

unsafe fn drain_encoded_audio_packets(
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    encoded_packet: *mut AVPacket,
    audio_packets_written: &mut u64,
) -> SdkResult<()> {
    loop {
        let receive = avcodec_receive_packet(encoder_context, encoded_packet);
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        if receive < 0 {
            return Err(ffmpeg_error("receive encoded AAC packet", receive));
        }
        av_packet_rescale_ts(
            encoded_packet,
            (*encoder_context).time_base,
            (*output_stream).time_base,
        );
        (*encoded_packet).stream_index = (*output_stream).index;
        check_ffmpeg(
            av_interleaved_write_frame(output_context, encoded_packet),
            "write encoded AAC packet",
        )?;
        *audio_packets_written += 1;
    }
}

unsafe fn drain_encoded_packets(
    encoder_context: *mut AVCodecContext,
    output_context: *mut AVFormatContext,
    output_stream: *mut AVStream,
    encoded_packet: *mut AVPacket,
    packets_written: &mut u64,
) -> SdkResult<()> {
    loop {
        let receive = avcodec_receive_packet(encoder_context, encoded_packet);
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        if receive < 0 {
            return Err(ffmpeg_error("receive encoded video packet", receive));
        }
        av_packet_rescale_ts(
            encoded_packet,
            (*encoder_context).time_base,
            (*output_stream).time_base,
        );
        (*encoded_packet).stream_index = (*output_stream).index;
        check_ffmpeg(
            av_interleaved_write_frame(output_context, encoded_packet),
            "write encoded video packet",
        )?;
        *packets_written += 1;
    }
}

unsafe fn rotate_yuv420_frame(
    source: *mut AVFrame,
    destination: *mut AVFrame,
    mode: RotationMode,
) -> SdkResult<()> {
    if source.is_null() || destination.is_null() {
        return Err(SdkError::file_operation(
            "cannot rotate video frame with null frame pointer",
        ));
    }
    if (*source).format != AV_PIX_FMT_YUV420P || (*destination).format != AV_PIX_FMT_YUV420P {
        return Err(SdkError::file_operation(
            "video rotation normalization only supports yuv420p frames",
        ));
    }
    let source_width = usize::try_from((*source).width)
        .map_err(|_| SdkError::file_operation("source video frame width overflow"))?;
    let source_height = usize::try_from((*source).height)
        .map_err(|_| SdkError::file_operation("source video frame height overflow"))?;
    let destination_width = usize::try_from((*destination).width)
        .map_err(|_| SdkError::file_operation("destination video frame width overflow"))?;
    let destination_height = usize::try_from((*destination).height)
        .map_err(|_| SdkError::file_operation("destination video frame height overflow"))?;

    rotate_plane(
        (*source).data[0],
        (*source).linesize[0],
        source_width,
        source_height,
        (*destination).data[0],
        (*destination).linesize[0],
        destination_width,
        destination_height,
        mode,
    )?;
    rotate_plane(
        (*source).data[1],
        (*source).linesize[1],
        source_width / 2,
        source_height / 2,
        (*destination).data[1],
        (*destination).linesize[1],
        destination_width / 2,
        destination_height / 2,
        mode,
    )?;
    rotate_plane(
        (*source).data[2],
        (*source).linesize[2],
        source_width / 2,
        source_height / 2,
        (*destination).data[2],
        (*destination).linesize[2],
        destination_width / 2,
        destination_height / 2,
        mode,
    )?;
    Ok(())
}

fn video_overlay_result_json(overlay: &VideoOverlay<'_>) -> serde_json::Value {
    match overlay {
        VideoOverlay::StaticImage(overlay) => serde_json::json!({
            "kind": "image",
            "width": overlay.width,
            "height": overlay.height,
            "opacity": overlay.opacity,
            "rotation_deg": overlay.rotation_deg,
            "keyframe_count": overlay.keyframes.len(),
        }),
        VideoOverlay::AnimatedRgba(overlay) => serde_json::json!({
            "kind": overlay.kind,
            "frame_count": overlay.frames.len(),
            "frame_duration_ms": overlay.frame_duration_ms,
            "opacity": overlay.opacity,
            "rotation_deg": overlay.rotation_deg,
            "keyframe_count": overlay.keyframes.len(),
        }),
    }
}

unsafe fn overlay_on_yuv420_frame(
    frame: *mut AVFrame,
    overlay: &VideoOverlay<'_>,
    frame_index: u64,
) -> SdkResult<()> {
    match overlay {
        VideoOverlay::StaticImage(overlay) => overlay_rgba_on_yuv420_frame(
            frame,
            &overlay.rgba,
            overlay.width,
            overlay.height,
            overlay,
            frame_index,
        ),
        VideoOverlay::AnimatedRgba(overlay) => {
            if overlay.frames.is_empty() {
                return Ok(());
            }
            let selected = usize::try_from(frame_index % overlay.frames.len() as u64)
                .map_err(|_| SdkError::file_operation("animated overlay frame index overflow"))?;
            let frame_data = &overlay.frames[selected];
            let placement = StaticImageOverlay {
                rgba: Vec::new(),
                width: frame_data.width,
                height: frame_data.height,
                center_x: overlay.center_x,
                center_y: overlay.center_y,
                width_ratio: overlay.width_ratio,
                height_ratio: overlay.height_ratio,
                anchor_x: overlay.anchor_x,
                anchor_y: overlay.anchor_y,
                scale: overlay.scale,
                opacity: overlay.opacity,
                rotation_deg: overlay.rotation_deg,
                keyframes: overlay.keyframes.clone(),
                frame_duration_ms: overlay.timeline_frame_duration_ms,
            };
            overlay_rgba_on_yuv420_frame(
                frame,
                &frame_data.rgba,
                frame_data.width,
                frame_data.height,
                &placement,
                frame_index,
            )
        }
    }
}

unsafe fn overlay_rgba_on_yuv420_frame(
    frame: *mut AVFrame,
    rgba: &[u8],
    rgba_width: u32,
    rgba_height: u32,
    overlay: &StaticImageOverlay,
    frame_index: u64,
) -> SdkResult<()> {
    if frame.is_null() {
        return Err(SdkError::file_operation(
            "cannot overlay image on null video frame",
        ));
    }
    if (*frame).format != AV_PIX_FMT_YUV420P {
        return Err(SdkError::file_operation(
            "static image overlay only supports yuv420p output frames",
        ));
    }
    let frame_width = usize::try_from((*frame).width)
        .map_err(|_| SdkError::file_operation("overlay frame width overflow"))?;
    let frame_height = usize::try_from((*frame).height)
        .map_err(|_| SdkError::file_operation("overlay frame height overflow"))?;
    let overlay_width = usize::try_from(rgba_width)
        .map_err(|_| SdkError::file_operation("overlay image width overflow"))?;
    let overlay_height = usize::try_from(rgba_height)
        .map_err(|_| SdkError::file_operation("overlay image height overflow"))?;
    let expected_overlay_len = overlay_width
        .checked_mul(overlay_height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| SdkError::file_operation("overlay image byte size overflow"))?;
    if rgba.len() != expected_overlay_len {
        return Err(SdkError::file_operation(format!(
            "overlay rgba length mismatch: got {}, expected {expected_overlay_len}",
            rgba.len()
        )));
    }
    if overlay_width == 0 || overlay_height == 0 || frame_width == 0 || frame_height == 0 {
        return Ok(());
    }
    let sampled = overlay.sample_at_frame(frame_index);

    let target_width =
        ((frame_width as f64) * overlay.width_ratio * sampled.scale).round() as isize;
    let target_height =
        ((frame_height as f64) * overlay.height_ratio * sampled.scale).round() as isize;
    if target_width <= 0 || target_height <= 0 {
        return Ok(());
    }
    let origin_x = ((frame_width as f64) * sampled.center_x
        - (target_width as f64) * overlay.anchor_x)
        .round() as isize;
    let origin_y = ((frame_height as f64) * sampled.center_y
        - (target_height as f64) * overlay.anchor_y)
        .round() as isize;

    let y_stride = usize::try_from((*frame).linesize[0])
        .map_err(|_| SdkError::file_operation("overlay Y stride overflow"))?;
    let u_stride = usize::try_from((*frame).linesize[1])
        .map_err(|_| SdkError::file_operation("overlay U stride overflow"))?;
    let v_stride = usize::try_from((*frame).linesize[2])
        .map_err(|_| SdkError::file_operation("overlay V stride overflow"))?;
    let y_plane = (*frame).data[0];
    let u_plane = (*frame).data[1];
    let v_plane = (*frame).data[2];
    if y_plane.is_null() || u_plane.is_null() || v_plane.is_null() {
        return Err(SdkError::file_operation(
            "overlay target frame has missing YUV planes",
        ));
    }

    for dy in 0..target_height {
        let frame_y = origin_y + dy;
        if frame_y < 0 || frame_y >= frame_height as isize {
            continue;
        }
        for dx in 0..target_width {
            let frame_x = origin_x + dx;
            if frame_x < 0 || frame_x >= frame_width as isize {
                continue;
            }
            let Some(src_offset) = rotated_rgba_sample_offset(
                dx,
                dy,
                target_width,
                target_height,
                overlay_width,
                overlay_height,
                sampled.rotation_deg,
            )?
            else {
                continue;
            };
            let alpha = ((rgba[src_offset + 3] as f64 / 255.0) * sampled.opacity).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let r = rgba[src_offset] as f64;
            let g = rgba[src_offset + 1] as f64;
            let b = rgba[src_offset + 2] as f64;
            let (overlay_y, overlay_u, overlay_v) = rgb_to_yuv_limited(r, g, b);
            let x = usize::try_from(frame_x)
                .map_err(|_| SdkError::file_operation("overlay frame x overflow"))?;
            let y = usize::try_from(frame_y)
                .map_err(|_| SdkError::file_operation("overlay frame y overflow"))?;
            let y_offset = y
                .checked_mul(y_stride)
                .and_then(|value| value.checked_add(x))
                .ok_or_else(|| SdkError::file_operation("overlay Y offset overflow"))?;
            blend_u8(y_plane.add(y_offset), overlay_y, alpha);

            let chroma_x = x / 2;
            let chroma_y = y / 2;
            let chroma_offset = chroma_y
                .checked_mul(u_stride)
                .and_then(|value| value.checked_add(chroma_x))
                .ok_or_else(|| SdkError::file_operation("overlay chroma offset overflow"))?;
            blend_u8(u_plane.add(chroma_offset), overlay_u, alpha);
            let v_offset = chroma_y
                .checked_mul(v_stride)
                .and_then(|value| value.checked_add(chroma_x))
                .ok_or_else(|| SdkError::file_operation("overlay V offset overflow"))?;
            blend_u8(v_plane.add(v_offset), overlay_v, alpha);
        }
    }
    Ok(())
}

fn rotated_rgba_sample_offset(
    dest_x: isize,
    dest_y: isize,
    dest_width: isize,
    dest_height: isize,
    source_width: usize,
    source_height: usize,
    rotation_deg: f64,
) -> SdkResult<Option<usize>> {
    if dest_width <= 0 || dest_height <= 0 || source_width == 0 || source_height == 0 {
        return Ok(None);
    }
    let normalized = rotation_deg.rem_euclid(360.0);
    let radians = (-normalized).to_radians();
    let cos = radians.cos();
    let sin = radians.sin();
    let dest_center_x = (dest_width as f64 - 1.0) / 2.0;
    let dest_center_y = (dest_height as f64 - 1.0) / 2.0;
    let source_center_x = (source_width as f64 - 1.0) / 2.0;
    let source_center_y = (source_height as f64 - 1.0) / 2.0;
    let scale_x = source_width as f64 / dest_width as f64;
    let scale_y = source_height as f64 / dest_height as f64;
    let centered_x = (dest_x as f64 - dest_center_x) * scale_x;
    let centered_y = (dest_y as f64 - dest_center_y) * scale_y;
    let source_x = centered_x * cos - centered_y * sin + source_center_x;
    let source_y = centered_x * sin + centered_y * cos + source_center_y;
    if source_x < 0.0
        || source_y < 0.0
        || source_x > (source_width - 1) as f64
        || source_y > (source_height - 1) as f64
    {
        return Ok(None);
    }
    let source_x = source_x.round() as usize;
    let source_y = source_y.round() as usize;
    source_y
        .checked_mul(source_width)
        .and_then(|value| value.checked_add(source_x))
        .and_then(|pixel| pixel.checked_mul(4))
        .map(Some)
        .ok_or_else(|| SdkError::file_operation("rotated overlay sample offset overflow"))
}

fn rgb_to_yuv_limited(r: f64, g: f64, b: f64) -> (u8, u8, u8) {
    let y = 16.0 + 0.257 * r + 0.504 * g + 0.098 * b;
    let u = 128.0 - 0.148 * r - 0.291 * g + 0.439 * b;
    let v = 128.0 + 0.439 * r - 0.368 * g - 0.071 * b;
    (
        y.round().clamp(0.0, 255.0) as u8,
        u.round().clamp(0.0, 255.0) as u8,
        v.round().clamp(0.0, 255.0) as u8,
    )
}

unsafe fn blend_u8(target: *mut u8, overlay: u8, alpha: f64) {
    let current = *target as f64;
    *target = (current * (1.0 - alpha) + (overlay as f64) * alpha)
        .round()
        .clamp(0.0, 255.0) as u8;
}

unsafe fn rotate_plane(
    source: *const u8,
    source_stride: c_int,
    source_width: usize,
    source_height: usize,
    destination: *mut u8,
    destination_stride: c_int,
    destination_width: usize,
    destination_height: usize,
    mode: RotationMode,
) -> SdkResult<()> {
    if source.is_null() || destination.is_null() {
        return Err(SdkError::file_operation(
            "cannot rotate video plane with null data pointer",
        ));
    }
    let source_stride = usize::try_from(source_stride)
        .map_err(|_| SdkError::file_operation("source video plane stride overflow"))?;
    let destination_stride = usize::try_from(destination_stride)
        .map_err(|_| SdkError::file_operation("destination video plane stride overflow"))?;
    let expected_dimensions = match mode {
        RotationMode::None | RotationMode::Rotate180 => {
            destination_width == source_width && destination_height == source_height
        }
        RotationMode::Rotate90 | RotationMode::Rotate270 => {
            destination_width == source_height && destination_height == source_width
        }
    };
    if !expected_dimensions {
        return Err(SdkError::file_operation(format!(
            "invalid video rotation plane dimensions: src={source_width}x{source_height}, dst={destination_width}x{destination_height}, mode={mode:?}"
        )));
    }

    for y in 0..source_height {
        for x in 0..source_width {
            let value = *source.add(y * source_stride + x);
            let (destination_x, destination_y) = match mode {
                RotationMode::None => (x, y),
                RotationMode::Rotate90 => (source_height - 1 - y, x),
                RotationMode::Rotate180 => (source_width - 1 - x, source_height - 1 - y),
                RotationMode::Rotate270 => (y, source_width - 1 - x),
            };
            *destination.add(destination_y * destination_stride + destination_x) = value;
        }
    }
    Ok(())
}

unsafe fn audio_channel_count(params: *const AVCodecParameters) -> SdkResult<c_int> {
    if params.is_null() {
        return Err(SdkError::file_operation(
            "ffmpeg audio parameters are missing",
        ));
    }
    let channels = if (*params).ch_layout.nb_channels > 0 {
        (*params).ch_layout.nb_channels
    } else {
        (*params).channels
    };
    if !(1..=8).contains(&channels) {
        return Err(SdkError::file_operation(format!(
            "unsupported audio channel count: {channels}"
        )));
    }
    Ok(channels)
}

unsafe fn audio_sample_rate(params: *const AVCodecParameters) -> SdkResult<c_int> {
    if params.is_null() {
        return Err(SdkError::file_operation(
            "ffmpeg audio parameters are missing",
        ));
    }
    let sample_rate = (*params).sample_rate;
    if !(8_000..=192_000).contains(&sample_rate) {
        return Err(SdkError::file_operation(format!(
            "unsupported audio sample rate: {sample_rate}"
        )));
    }
    Ok(sample_rate)
}

unsafe fn audio_channel_layout(
    params: *const AVCodecParameters,
    channels: c_int,
) -> SdkResult<ChannelLayoutGuard> {
    let mut layout = ChannelLayoutGuard::zeroed();
    if !params.is_null() && (*params).ch_layout.nb_channels > 0 {
        check_ffmpeg(
            av_channel_layout_copy(layout.as_mut_ptr(), &(*params).ch_layout),
            "copy audio channel layout",
        )?;
        layout.initialized = true;
        return Ok(layout);
    }
    layout.set_default(channels);
    Ok(layout)
}

fn audio_pcm_s16_byte_len(channels: c_int, samples: c_int) -> SdkResult<usize> {
    if channels <= 0 || samples < 0 {
        return Err(SdkError::file_operation(
            "invalid audio PCM byte length request",
        ));
    }
    usize::try_from(channels)
        .ok()
        .and_then(|channel_count| {
            usize::try_from(samples)
                .ok()
                .and_then(|sample_count| channel_count.checked_mul(sample_count))
        })
        .and_then(|sample_values| sample_values.checked_mul(2))
        .ok_or_else(|| SdkError::file_operation("audio PCM byte length overflow"))
}

#[derive(Clone, Copy, Debug)]
struct AudioGainEnvelope {
    volume: f64,
    fade_in_ms: i64,
    fade_out_ms: i64,
    duration_ms: Option<i64>,
}

impl AudioGainEnvelope {
    fn from_options(options: &serde_json::Value, duration_ms: Option<i64>) -> SdkResult<Self> {
        let volume = json_f64_option(options, "volume")?.unwrap_or(1.0);
        if !(0.0..=4.0).contains(&volume) {
            return Err(SdkError::invalid_input(format!(
                "audio volume must be 0.0..4.0, got {volume}"
            )));
        }
        let fade_in_ms = json_i64_option(options, "fade_in_ms")?.unwrap_or(0);
        if fade_in_ms < 0 {
            return Err(SdkError::invalid_input(format!(
                "audio fade_in_ms must be >= 0, got {fade_in_ms}"
            )));
        }
        let fade_out_ms = json_i64_option(options, "fade_out_ms")?.unwrap_or(0);
        if fade_out_ms < 0 {
            return Err(SdkError::invalid_input(format!(
                "audio fade_out_ms must be >= 0, got {fade_out_ms}"
            )));
        }
        Ok(Self {
            volume,
            fade_in_ms,
            fade_out_ms,
            duration_ms,
        })
    }

    fn gain_for_sample(self, sample_index: u64, sample_rate: c_int) -> f32 {
        let mut gain = self.volume;
        if self.fade_in_ms > 0 {
            let fade_in_samples = duration_ms_to_samples(self.fade_in_ms, sample_rate);
            if fade_in_samples > 0 && sample_index < fade_in_samples {
                gain *= sample_index as f64 / fade_in_samples as f64;
            }
        }
        if self.fade_out_ms > 0 {
            if let Some(duration_ms) = self.duration_ms {
                let total_samples = duration_ms_to_samples(duration_ms.max(0), sample_rate);
                let fade_out_samples = duration_ms_to_samples(self.fade_out_ms, sample_rate);
                if total_samples > 0
                    && fade_out_samples > 0
                    && sample_index < total_samples
                    && sample_index >= total_samples.saturating_sub(fade_out_samples)
                {
                    let remaining = total_samples.saturating_sub(sample_index);
                    gain *= remaining as f64 / fade_out_samples as f64;
                }
            }
        }
        gain.clamp(0.0, 4.0) as f32
    }
}

fn duration_ms_to_samples(duration_ms: i64, sample_rate: c_int) -> u64 {
    if duration_ms <= 0 || sample_rate <= 0 {
        return 0;
    }
    u64::try_from(duration_ms)
        .ok()
        .and_then(|duration| duration.checked_mul(u64::try_from(sample_rate).ok()?))
        .map(|value| value / 1000)
        .unwrap_or(u64::MAX)
}

unsafe fn apply_audio_gain_envelope(
    data: *mut *mut u8,
    channels: c_int,
    samples: c_int,
    sample_rate: c_int,
    base_sample_index: u64,
    envelope: AudioGainEnvelope,
) -> SdkResult<()> {
    if data.is_null() || channels <= 0 || samples <= 0 {
        return Ok(());
    }
    let channels = usize::try_from(channels)
        .map_err(|_| SdkError::file_operation("audio channel count overflow"))?;
    let samples = usize::try_from(samples)
        .map_err(|_| SdkError::file_operation("audio sample count overflow"))?;
    for channel in 0..channels {
        let plane = *data.add(channel) as *mut f32;
        if plane.is_null() {
            continue;
        }
        let samples_slice = std::slice::from_raw_parts_mut(plane, samples);
        for (offset, sample) in samples_slice.iter_mut().enumerate() {
            let sample_index = base_sample_index.saturating_add(offset as u64);
            *sample *= envelope.gain_for_sample(sample_index, sample_rate);
        }
    }
    Ok(())
}

fn write_wav_pcm_s16(
    path: &Path,
    channels: c_int,
    sample_rate: c_int,
    pcm: &[u8],
) -> SdkResult<()> {
    let channel_count = u16::try_from(channels)
        .map_err(|_| SdkError::file_operation("audio channel count overflow"))?;
    let sample_rate_u32 = u32::try_from(sample_rate)
        .map_err(|_| SdkError::file_operation("audio sample rate overflow"))?;
    let data_len = u32::try_from(pcm.len())
        .map_err(|_| SdkError::file_operation("WAV output is too large"))?;
    let byte_rate = sample_rate_u32
        .checked_mul(u32::from(channel_count))
        .and_then(|value| value.checked_mul(2))
        .ok_or_else(|| SdkError::file_operation("WAV byte rate overflow"))?;
    let block_align = channel_count
        .checked_mul(2)
        .ok_or_else(|| SdkError::file_operation("WAV block align overflow"))?;
    let riff_size = 36_u32
        .checked_add(data_len)
        .ok_or_else(|| SdkError::file_operation("WAV RIFF size overflow"))?;

    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&channel_count.to_le_bytes());
    wav.extend_from_slice(&sample_rate_u32.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);

    std::fs::write(path, wav).map_err(map_io_error)
}

unsafe fn frame_timestamp_ms(frame: *mut AVFrame, input_time_base: AVRational) -> Option<i64> {
    let timestamp = if (*frame).pts >= 0 {
        (*frame).pts
    } else {
        (*frame).pkt_dts
    };
    if timestamp < 0 || input_time_base.num <= 0 || input_time_base.den <= 0 {
        return None;
    }
    let millis = i128::from(timestamp)
        .checked_mul(i128::from(input_time_base.num))?
        .checked_mul(1000)?
        .checked_div(i128::from(input_time_base.den))?;
    i64::try_from(millis).ok()
}

unsafe fn packet_timestamp_ms(packet: *mut AVPacket, time_base: AVRational) -> Option<i64> {
    let timestamp = if (*packet).pts >= 0 {
        (*packet).pts
    } else {
        (*packet).dts
    };
    if timestamp < 0 || time_base.num <= 0 || time_base.den <= 0 {
        return None;
    }
    let millis = i128::from(timestamp)
        .checked_mul(i128::from(time_base.num))?
        .checked_mul(1000)?
        .checked_div(i128::from(time_base.den))?;
    i64::try_from(millis).ok()
}

unsafe fn should_skip_packet_for_window(
    packet: *mut AVPacket,
    time_base: AVRational,
    start_ms: i64,
    duration_ms: Option<i64>,
) -> bool {
    let Some(timestamp_ms) = packet_timestamp_ms(packet, time_base) else {
        return false;
    };
    if timestamp_ms < start_ms {
        return true;
    }
    duration_ms
        .and_then(|duration| start_ms.checked_add(duration))
        .is_some_and(|end_ms| timestamp_ms > end_ms)
}

unsafe fn shift_packet_timestamp_to_trim_start(
    packet: *mut AVPacket,
    time_base: AVRational,
    trim: TrimWindow,
) -> SdkResult<()> {
    if trim.start_ms == 0 {
        return Ok(());
    }
    if time_base.num <= 0 || time_base.den <= 0 {
        return Ok(());
    }
    let offset = i128::from(trim.start_ms)
        .checked_mul(i128::from(time_base.den))
        .and_then(|value| value.checked_div(i128::from(time_base.num)))
        .and_then(|value| value.checked_div(1000))
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| SdkError::file_operation("media trim timestamp offset overflow"))?;
    if (*packet).pts >= 0 {
        (*packet).pts = (*packet).pts.saturating_sub(offset).max(0);
    }
    if (*packet).dts >= 0 {
        (*packet).dts = (*packet).dts.saturating_sub(offset).max(0);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct TrimWindow {
    start_ms: i64,
    duration_ms: Option<i64>,
}

impl TrimWindow {
    fn end_ms(self) -> Option<i64> {
        self.duration_ms
            .and_then(|duration_ms| self.start_ms.checked_add(duration_ms))
    }
}

unsafe fn decode_first_frame(
    format_context: *mut AVFormatContext,
    codec_context: *mut AVCodecContext,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
    stream_index: c_int,
    rotation_mode: RotationMode,
) -> SdkResult<(u32, u32, Vec<u8>)> {
    loop {
        let read = av_read_frame(format_context, packet);
        if read == AVERROR_EOF {
            break;
        }
        if read < 0 {
            return Err(ffmpeg_error("read webm packet", read));
        }

        if (*packet).stream_index == stream_index {
            let send = avcodec_send_packet(codec_context, packet);
            av_packet_unref(packet);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send webm packet to decoder", send));
            }
            if let Some(decoded) = receive_first_frame(codec_context, frame, rotation_mode)? {
                return Ok(decoded);
            }
        } else {
            av_packet_unref(packet);
        }
    }

    let drain = avcodec_send_packet(codec_context, ptr::null());
    if drain < 0 && drain != AVERROR_EOF {
        return Err(ffmpeg_error("drain webm decoder", drain));
    }
    if let Some(decoded) = receive_first_frame(codec_context, frame, rotation_mode)? {
        return Ok(decoded);
    }

    Err(SdkError::file_operation(
        "ffmpeg decoded no video frames from WebM",
    ))
}

unsafe fn receive_first_frame(
    codec_context: *mut AVCodecContext,
    frame: *mut AVFrame,
    rotation_mode: RotationMode,
) -> SdkResult<Option<(u32, u32, Vec<u8>)>> {
    loop {
        let receive = avcodec_receive_frame(codec_context, frame);
        if receive == 0 {
            let (width, height, mut rgba) = convert_frame_to_rgba(frame)?;
            unpremultiply_rgba(&mut rgba);
            return rotate_rgba_frame(width, height, rgba, rotation_mode).map(Some);
        }
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(None);
        }
        return Err(ffmpeg_error("receive decoded webm frame", receive));
    }
}

unsafe fn decode_frame_sequence(
    format_context: *mut AVFormatContext,
    codec_context: *mut AVCodecContext,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
    stream_index: c_int,
    output_dir: &Path,
    max_frames: usize,
) -> SdkResult<Vec<String>> {
    let mut frames = Vec::new();
    loop {
        let read = av_read_frame(format_context, packet);
        if read == AVERROR_EOF {
            break;
        }
        if read < 0 {
            return Err(ffmpeg_error("read webm packet", read));
        }

        if (*packet).stream_index == stream_index {
            let send = avcodec_send_packet(codec_context, packet);
            av_packet_unref(packet);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send webm packet to decoder", send));
            }
            receive_frame_sequence(codec_context, frame, output_dir, &mut frames, max_frames)?;
            if frames.len() >= max_frames {
                return Ok(frames);
            }
        } else {
            av_packet_unref(packet);
        }
    }

    let drain = avcodec_send_packet(codec_context, ptr::null());
    if drain < 0 && drain != AVERROR_EOF {
        return Err(ffmpeg_error("drain webm decoder", drain));
    }
    receive_frame_sequence(codec_context, frame, output_dir, &mut frames, max_frames)?;

    if frames.is_empty() {
        return Err(SdkError::file_operation(
            "ffmpeg decoded no video frames from WebM",
        ));
    }
    Ok(frames)
}

unsafe fn decode_rgba_frame_sequence(
    format_context: *mut AVFormatContext,
    codec_context: *mut AVCodecContext,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
    stream_index: c_int,
    output_dir: &Path,
    max_frames: usize,
) -> SdkResult<Vec<WebmRgbaFrame>> {
    let mut frames = Vec::new();
    loop {
        let read = av_read_frame(format_context, packet);
        if read == AVERROR_EOF {
            break;
        }
        if read < 0 {
            return Err(ffmpeg_error("read webm packet", read));
        }

        if (*packet).stream_index == stream_index {
            let send = avcodec_send_packet(codec_context, packet);
            av_packet_unref(packet);
            if send < 0 && send != AVERROR_EAGAIN {
                return Err(ffmpeg_error("send webm packet to decoder", send));
            }
            receive_rgba_frame_sequence(codec_context, frame, output_dir, &mut frames, max_frames)?;
            if frames.len() >= max_frames {
                return Ok(frames);
            }
        } else {
            av_packet_unref(packet);
        }
    }

    let drain = avcodec_send_packet(codec_context, ptr::null());
    if drain < 0 && drain != AVERROR_EOF {
        return Err(ffmpeg_error("drain webm decoder", drain));
    }
    receive_rgba_frame_sequence(codec_context, frame, output_dir, &mut frames, max_frames)?;

    if frames.is_empty() {
        return Err(SdkError::file_operation(
            "ffmpeg decoded no video frames from WebM",
        ));
    }
    Ok(frames)
}

unsafe fn receive_frame_sequence(
    codec_context: *mut AVCodecContext,
    frame: *mut AVFrame,
    output_dir: &Path,
    frames: &mut Vec<String>,
    max_frames: usize,
) -> SdkResult<()> {
    loop {
        let receive = avcodec_receive_frame(codec_context, frame);
        if receive == 0 {
            if frames.len() >= max_frames {
                return Ok(());
            }
            let (width, height, mut rgba) = convert_frame_to_rgba(frame)?;
            unpremultiply_rgba(&mut rgba);
            let filename = format!("{:04}.png", frames.len());
            write_png_rgba(&output_dir.join(&filename), width, height, &rgba)?;
            frames.push(filename);
            continue;
        }
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        return Err(ffmpeg_error("receive decoded webm frame", receive));
    }
}

unsafe fn receive_rgba_frame_sequence(
    codec_context: *mut AVCodecContext,
    frame: *mut AVFrame,
    output_dir: &Path,
    frames: &mut Vec<WebmRgbaFrame>,
    max_frames: usize,
) -> SdkResult<()> {
    loop {
        let receive = avcodec_receive_frame(codec_context, frame);
        if receive == 0 {
            if frames.len() >= max_frames {
                return Ok(());
            }
            // The decoded WebM alpha plane and YUV colors are already independent.
            let (width, height, rgba) = convert_frame_to_rgba(frame)?;
            let filename = format!("{:04}.rgba", frames.len());
            let byte_count = rgba.len();
            std::fs::write(output_dir.join(&filename), rgba).map_err(map_io_error)?;
            frames.push(WebmRgbaFrame {
                filename,
                width,
                height,
                byte_count,
            });
            continue;
        }
        if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
            return Ok(());
        }
        return Err(ffmpeg_error("receive decoded webm frame", receive));
    }
}

unsafe fn frame_duration_ms_from_stream(stream: *mut AVStream) -> u32 {
    if stream.is_null() {
        return DEFAULT_WEBM_FRAME_DURATION_MS;
    }
    let avg = (*stream).avg_frame_rate;
    if avg.num > 0 && avg.den > 0 {
        let duration = ((avg.den as u64) * 1000) / (avg.num as u64);
        if duration > 0 {
            return duration.clamp(1, 1000) as u32;
        }
    }
    let real = (*stream).r_frame_rate;
    if real.num > 0 && real.den > 0 {
        let duration = ((real.den as u64) * 1000) / (real.num as u64);
        if duration > 0 {
            return duration.clamp(1, 1000) as u32;
        }
    }
    DEFAULT_WEBM_FRAME_DURATION_MS
}

unsafe fn stream_duration_ms(stream: *mut AVStream) -> Option<i64> {
    if stream.is_null() || (*stream).duration <= 0 {
        return None;
    }
    let time_base = (*stream).time_base;
    if time_base.num <= 0 || time_base.den <= 0 {
        return None;
    }
    let duration = i128::from((*stream).duration)
        .checked_mul(i128::from(time_base.num))?
        .checked_mul(1000)?
        .checked_div(i128::from(time_base.den))?;
    i64::try_from(duration).ok().filter(|value| *value > 0)
}

unsafe fn estimate_video_frame_total(stream: *mut AVStream, duration_ms: Option<i64>) -> u64 {
    if stream.is_null() {
        return 100;
    }
    if let Some(duration_ms) = duration_ms.filter(|value| *value > 0) {
        let frame_duration_ms = u64::from(frame_duration_ms_from_stream(stream)).max(1);
        return ((duration_ms as u64).saturating_add(frame_duration_ms - 1) / frame_duration_ms)
            .max(1);
    }
    if (*stream).nb_frames > 0 {
        return (*stream).nb_frames as u64;
    }
    if let Some(duration_ms) = stream_duration_ms(stream) {
        let frame_duration_ms = u64::from(frame_duration_ms_from_stream(stream)).max(1);
        return ((duration_ms as u64).saturating_add(frame_duration_ms - 1) / frame_duration_ms)
            .max(1);
    }
    100
}

fn media_type_name(value: c_int) -> &'static str {
    match value {
        AVMEDIA_TYPE_VIDEO => "video",
        AVMEDIA_TYPE_AUDIO => "audio",
        AVMEDIA_TYPE_SUBTITLE => "subtitle",
        _ => "unknown",
    }
}

fn ensure_not_cancelled(token: Option<&CancellationToken>) -> SdkResult<()> {
    if token.is_some_and(CancellationToken::is_cancelled) {
        Err(crate::SdkError::operation_cancelled())
    } else {
        Ok(())
    }
}

fn positive_i32(value: c_int) -> Option<c_int> {
    (value > 0).then_some(value)
}

fn positive_i64(value: i64) -> Option<i64> {
    (value > 0).then_some(value)
}

fn rational_string(value: AVRational) -> Option<String> {
    if value.num > 0 && value.den > 0 {
        Some(format!("{}/{}", value.num, value.den))
    } else {
        None
    }
}

unsafe fn stream_rotation_degrees(stream: *mut AVStream) -> Option<i32> {
    if stream.is_null() || (*stream).side_data.is_null() || (*stream).nb_side_data <= 0 {
        return None;
    }
    let side_data =
        std::slice::from_raw_parts((*stream).side_data, (*stream).nb_side_data as usize);
    for item in side_data {
        if item.side_data_type != AV_PKT_DATA_DISPLAYMATRIX || item.data.is_null() {
            continue;
        }
        let rotation = av_display_rotation_get(item.data as *const i32);
        if rotation.is_finite() {
            return Some(normalize_display_matrix_rotation_degrees(rotation));
        }
    }
    None
}

fn normalize_display_matrix_rotation_degrees(rotation: f64) -> i32 {
    // Matches the legacy message_media.rs get_rotation semantics: FFmpeg's
    // display matrix value uses the opposite sign from the pixel transform
    // we must bake into re-encoded frames.
    normalize_rotation_degrees(-(rotation.round() as i32))
}

fn normalize_rotation_degrees(degrees: i32) -> i32 {
    let mut normalized = degrees % 360;
    if normalized < 0 {
        normalized += 360;
    }
    match normalized {
        90 | 180 | 270 => normalized,
        _ => 0,
    }
}

fn display_dimensions(width: c_int, height: c_int, rotation_degrees: i32) -> (c_int, c_int) {
    if matches!(normalize_rotation_degrees(rotation_degrees), 90 | 270) {
        (height, width)
    } else {
        (width, height)
    }
}

fn rotate_rgba_frame(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    mode: RotationMode,
) -> SdkResult<(u32, u32, Vec<u8>)> {
    if mode == RotationMode::None {
        return Ok((width, height, rgba));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| SdkError::file_operation("rgba frame width overflow"))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| SdkError::file_operation("rgba frame height overflow"))?;
    let expected_len = width_usize
        .checked_mul(height_usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| SdkError::file_operation("rgba frame byte size overflow"))?;
    if rgba.len() != expected_len {
        return Err(SdkError::file_operation(format!(
            "rgba frame length mismatch: got {}, expected {expected_len}",
            rgba.len()
        )));
    }

    let (output_width, output_height) = if mode.swaps_dimensions() {
        (height_usize, width_usize)
    } else {
        (width_usize, height_usize)
    };
    let mut output = vec![0_u8; expected_len];
    for y in 0..height_usize {
        for x in 0..width_usize {
            let (destination_x, destination_y) = match mode {
                RotationMode::None => (x, y),
                RotationMode::Rotate90 => (height_usize - 1 - y, x),
                RotationMode::Rotate180 => (width_usize - 1 - x, height_usize - 1 - y),
                RotationMode::Rotate270 => (y, width_usize - 1 - x),
            };
            let source_offset = (y * width_usize + x) * 4;
            let destination_offset = (destination_y * output_width + destination_x) * 4;
            output[destination_offset..destination_offset + 4]
                .copy_from_slice(&rgba[source_offset..source_offset + 4]);
        }
    }

    Ok((
        u32::try_from(output_width)
            .map_err(|_| SdkError::file_operation("rotated rgba width overflow"))?,
        u32::try_from(output_height)
            .map_err(|_| SdkError::file_operation("rotated rgba height overflow"))?,
        output,
    ))
}

unsafe fn convert_frame_to_rgba(frame: *mut AVFrame) -> SdkResult<(u32, u32, Vec<u8>)> {
    let width = (*frame).width;
    let height = (*frame).height;
    let format = (*frame).format;
    if width <= 0 || height <= 0 {
        return Err(SdkError::file_operation(format!(
            "decoded webm frame has invalid size: {width}x{height}"
        )));
    }

    let width_usize = usize::try_from(width)
        .map_err(|_| SdkError::file_operation("decoded webm frame width overflow"))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| SdkError::file_operation("decoded webm frame height overflow"))?;
    let pixels = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| SdkError::file_operation("decoded webm frame pixel count overflow"))?;
    if pixels > 64_000_000 {
        return Err(SdkError::file_operation(format!(
            "decoded webm frame is too large: {width}x{height}"
        )));
    }
    let byte_len = pixels
        .checked_mul(4)
        .ok_or_else(|| SdkError::file_operation("decoded webm frame byte overflow"))?;

    let sws = SwsContextGuard(sws_getContext(
        width,
        height,
        format,
        width,
        height,
        AV_PIX_FMT_RGBA,
        SWS_BILINEAR,
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null(),
    ));
    if sws.0.is_null() {
        return Err(SdkError::file_operation(format!(
            "ffmpeg could not convert webm frame format {format} to RGBA"
        )));
    }

    let mut rgba = vec![0u8; byte_len];
    let src_data = (*frame).data.map(|data| data as *const u8);
    let mut dst_data = [
        rgba.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
    ];
    let dst_stride = [width * 4, 0, 0, 0];
    let scaled = sws_scale(
        sws.0,
        src_data.as_ptr(),
        (*frame).linesize.as_ptr(),
        0,
        height,
        dst_data.as_mut_ptr(),
        dst_stride.as_ptr(),
    );
    if scaled != height {
        return Err(SdkError::file_operation(format!(
            "ffmpeg converted {scaled} rows from webm frame, expected {height}"
        )));
    }

    Ok((width as u32, height as u32, rgba))
}

fn unpremultiply_rgba(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = pixel[3] as u16;
        if alpha == 0 {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 0;
        } else if alpha < 255 {
            pixel[0] = ((pixel[0] as u16 * 255) / alpha).min(255) as u8;
            pixel[1] = ((pixel[1] as u16 * 255) / alpha).min(255) as u8;
            pixel[2] = ((pixel[2] as u16 * 255) / alpha).min(255) as u8;
        }
    }
}

fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> SdkResult<()> {
    let png = encode_png_rgba(width, height, rgba)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io_error)?;
    }
    std::fs::write(path, png).map_err(map_io_error)
}

/// Encodes RGBA pixels using the same PNG format as cached WebM frames.
pub(crate) fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> SdkResult<Vec<u8>> {
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| SdkError::file_operation("png rgba size overflow"))?;
    if rgba.len() != expected_len {
        return Err(SdkError::file_operation(format!(
            "png rgba buffer length mismatch: got {}, expected {expected_len}",
            rgba.len()
        )));
    }

    let row_len = usize::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(4))
        .ok_or_else(|| SdkError::file_operation("png row size overflow"))?;
    let filtered_len = usize::try_from(height)
        .ok()
        .and_then(|h| row_len.checked_add(1).and_then(|row| row.checked_mul(h)))
        .ok_or_else(|| SdkError::file_operation("png filtered data overflow"))?;
    let mut filtered = Vec::with_capacity(filtered_len);
    for row in rgba.chunks_exact(row_len) {
        filtered.push(0);
        filtered.extend_from_slice(row);
    }

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    append_png_chunk(&mut png, b"IHDR", &ihdr);

    let compressed = zlib_store(&filtered);
    append_png_chunk(&mut png, b"IDAT", &compressed);
    append_png_chunk(&mut png, b"IEND", &[]);

    Ok(png)
}

fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() + (data.len() / 65_535 + 1) * 5 + 6);
    output.extend_from_slice(&[0x78, 0x01]);
    let mut remaining = data;
    while !remaining.is_empty() {
        let block_len = remaining.len().min(65_535);
        let final_block = block_len == remaining.len();
        output.push(if final_block { 0x01 } else { 0x00 });
        let len = block_len as u16;
        output.extend_from_slice(&len.to_le_bytes());
        output.extend_from_slice(&(!len).to_le_bytes());
        output.extend_from_slice(&remaining[..block_len]);
        remaining = &remaining[block_len..];
    }
    if data.is_empty() {
        output.push(0x01);
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&(!0u16).to_le_bytes());
    }
    output.extend_from_slice(&adler32(data).to_be_bytes());
    output
}

fn append_png_chunk(output: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    output.extend_from_slice(&(data.len() as u32).to_be_bytes());
    output.extend_from_slice(chunk_type);
    output.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(chunk_type.len() + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    output.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn check_ffmpeg(result: c_int, action: &str) -> SdkResult<()> {
    if result < 0 {
        return Err(ffmpeg_error(action, result));
    }
    Ok(())
}

fn ffmpeg_error(action: &str, code: c_int) -> SdkError {
    let mut buffer = [0 as c_char; 256];
    let message = unsafe {
        if av_strerror(code, buffer.as_mut_ptr(), buffer.len()) == 0 {
            CStr::from_ptr(buffer.as_ptr())
                .to_string_lossy()
                .into_owned()
        } else {
            format!("ffmpeg error {code}")
        }
    };
    SdkError::file_operation(format!("ffmpeg failed to {action}: {message}"))
}

unsafe fn set_avoption_channel_layout(
    obj: *mut c_void,
    key: &str,
    layout: *const AVChannelLayout,
) -> SdkResult<()> {
    let key = CString::new(key)
        .map_err(|_| SdkError::file_operation("ffmpeg option key contains interior nul byte"))?;
    check_ffmpeg(
        av_opt_set_chlayout(obj, key.as_ptr(), layout, 0),
        "set FFmpeg channel layout option",
    )
}

fn map_io_error(error: std::io::Error) -> SdkError {
    SdkError::file_operation(format!("ffmpeg media io error: {error}"))
}

fn ffi_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

struct FormatContext(*mut AVFormatContext);

impl Drop for FormatContext {
    fn drop(&mut self) {
        unsafe {
            avformat_close_input(&mut self.0);
        }
    }
}

struct HeaderOptions {
    dictionary: *mut AVDictionary,
}

impl HeaderOptions {
    fn new() -> Self {
        Self {
            dictionary: ptr::null_mut(),
        }
    }

    fn set(&mut self, key: &str, value: &str) -> SdkResult<()> {
        let key = CString::new(key).map_err(|_| {
            SdkError::file_operation("ffmpeg option key contains interior nul byte")
        })?;
        let value = CString::new(value).map_err(|_| {
            SdkError::file_operation("ffmpeg option value contains interior nul byte")
        })?;
        unsafe {
            check_ffmpeg(
                av_dict_set(&mut self.dictionary, key.as_ptr(), value.as_ptr(), 0),
                "set media output option",
            )
        }
    }

    fn as_mut_ptr(&mut self) -> *mut *mut AVDictionary {
        &mut self.dictionary
    }
}

impl Drop for HeaderOptions {
    fn drop(&mut self) {
        unsafe {
            av_dict_free(&mut self.dictionary);
        }
    }
}

struct ChannelLayoutGuard {
    layout: AVChannelLayout,
    initialized: bool,
}

impl ChannelLayoutGuard {
    fn zeroed() -> Self {
        Self {
            layout: AVChannelLayout {
                order: 0,
                nb_channels: 0,
                u: AVChannelLayoutUnion { mask: 0 },
                opaque: ptr::null_mut(),
            },
            initialized: false,
        }
    }

    unsafe fn default_for_channels(channels: c_int) -> SdkResult<Self> {
        let mut layout = Self::zeroed();
        layout.set_default(channels);
        Ok(layout)
    }

    unsafe fn set_default(&mut self, channels: c_int) {
        av_channel_layout_default(&mut self.layout, channels);
        self.initialized = true;
    }

    fn as_mut_ptr(&mut self) -> *mut AVChannelLayout {
        &mut self.layout
    }
}

impl Drop for ChannelLayoutGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                av_channel_layout_uninit(&mut self.layout);
            }
        }
    }
}

struct AudioSamplesBuffer {
    data: *mut *mut u8,
}

impl AudioSamplesBuffer {
    unsafe fn new(channels: c_int, samples: c_int, sample_fmt: c_int) -> SdkResult<Self> {
        let mut data = ptr::null_mut();
        check_ffmpeg(
            av_samples_alloc_array_and_samples(
                &mut data,
                ptr::null_mut(),
                channels,
                samples,
                sample_fmt,
                0,
            ),
            "allocate audio samples buffer",
        )?;
        if data.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg returned null audio samples buffer",
            ));
        }
        Ok(Self { data })
    }
}

impl Drop for AudioSamplesBuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.data.is_null() {
                av_freep(self.data as *mut c_void);
                av_freep(&mut self.data as *mut *mut *mut u8 as *mut c_void);
            }
        }
    }
}

struct AudioFifo(*mut AVAudioFifo);

impl AudioFifo {
    unsafe fn new(sample_fmt: c_int, channels: c_int, samples: c_int) -> SdkResult<Self> {
        let fifo = av_audio_fifo_alloc(sample_fmt, channels, samples.max(1));
        if fifo.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not allocate audio fifo",
            ));
        }
        Ok(Self(fifo))
    }
}

impl Drop for AudioFifo {
    fn drop(&mut self) {
        unsafe {
            av_audio_fifo_free(self.0);
        }
    }
}

struct OutputFormatContext {
    context: *mut AVFormatContext,
    io_open: bool,
}

impl OutputFormatContext {
    fn new(context: *mut AVFormatContext) -> Self {
        Self {
            context,
            io_open: false,
        }
    }

    fn mark_io_open(&mut self) {
        self.io_open = true;
    }
}

impl Drop for OutputFormatContext {
    fn drop(&mut self) {
        unsafe {
            if self.io_open && !self.context.is_null() {
                let close_result = avio_closep(&mut (*self.context).pb);
                if close_result < 0 {
                    tracing::warn!(
                        error_code = close_result,
                        "ffmpeg failed to close media output io"
                    );
                }
            }
            avformat_free_context(self.context);
        }
    }
}

struct CodecContext(*mut AVCodecContext);

impl CodecContext {
    unsafe fn new(decoder: *const AVCodec) -> SdkResult<Self> {
        let context = avcodec_alloc_context3(decoder);
        if context.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not allocate video decoder context",
            ));
        }
        Ok(Self(context))
    }
}

impl Drop for CodecContext {
    fn drop(&mut self) {
        unsafe {
            avcodec_free_context(&mut self.0);
        }
    }
}

struct Packet(*mut AVPacket);

impl Packet {
    unsafe fn new() -> SdkResult<Self> {
        let packet = av_packet_alloc();
        if packet.is_null() {
            return Err(SdkError::file_operation("ffmpeg could not allocate packet"));
        }
        Ok(Self(packet))
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        unsafe {
            av_packet_free(&mut self.0);
        }
    }
}

struct Frame(*mut AVFrame);

impl Frame {
    unsafe fn new() -> SdkResult<Self> {
        let frame = av_frame_alloc();
        if frame.is_null() {
            return Err(SdkError::file_operation(
                "ffmpeg could not allocate video frame",
            ));
        }
        Ok(Self(frame))
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            av_frame_free(&mut self.0);
        }
    }
}

struct SwsContextGuard(*mut SwsContext);

impl Drop for SwsContextGuard {
    fn drop(&mut self) {
        unsafe {
            sws_freeContext(self.0);
        }
    }
}

struct SwrContextGuard(*mut SwrContext);

impl Drop for SwrContextGuard {
    fn drop(&mut self) {
        unsafe {
            swr_free(&mut self.0);
        }
    }
}
