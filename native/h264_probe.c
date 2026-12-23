#include <signal.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <stdlib.h>
#include <string.h>
#ifdef RDPM_HAVE_FFMPEG
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <freerdp/codec/color.h>
#include <freerdp/codec/h264.h>
#include <freerdp/freerdp.h>

// Synthetic red IDR, libx264 yuv420p 320x240, zerolatency, one thread, no SEI.
static const unsigned char sample[] = {
  0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x0d, 0xac, 0xb2, 0x02, 0x83,
  0xf6, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x20, 0x00, 0x00, 0x06, 0x51,
  0xe2, 0x85, 0x49, 0x00, 0x00, 0x00, 0x01, 0x68, 0xeb, 0xc3, 0xcb, 0x22,
  0xc0, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x04, 0xbf, 0xfe, 0xe8, 0xc9,
  0xfc, 0xcb, 0x2b, 0x2f, 0xe3, 0xd4, 0x37, 0xb3, 0x46, 0x29, 0xb3, 0x49,
  0xa7, 0x1c, 0xc2, 0x3d, 0x1d, 0x30, 0xea, 0xf5, 0x1c, 0xa3, 0xe4, 0x36,
  0x8c, 0x45, 0xe5, 0x11, 0x0c, 0x00, 0x06, 0x02, 0x28, 0xa1, 0x23, 0xc3,
  0x6c, 0x88, 0x8b, 0xd5, 0x3b, 0x03, 0x90, 0x00, 0x00, 0x22, 0x60, 0xff,
  0x8e, 0x2d, 0x94, 0xc9, 0x66, 0xf1, 0x61, 0x24, 0xe6, 0x71
};

// Do not accept FFmpeg's automatic fallback to software as a successful test.
static enum AVPixelFormat select_hw(AVCodecContext* ctx, const enum AVPixelFormat* formats) {
    AVHWDeviceContext* dev = (AVHWDeviceContext*)ctx->hw_device_ctx->data;
    enum AVPixelFormat want = dev->type == AV_HWDEVICE_TYPE_CUDA ? AV_PIX_FMT_CUDA : AV_PIX_FMT_VAAPI;
    for (; *formats != AV_PIX_FMT_NONE; formats++)
        if (*formats == want) return want;
    return AV_PIX_FMT_NONE;
}

static int check_device(void) {
    const char* backend = getenv("FREERDP_HWCTX_TYPE");
    const char* device = getenv("FREERDP_HWCTX_DEVICE");
    enum AVHWDeviceType type = av_hwdevice_find_type_by_name(backend ? backend : "vaapi");
    if (type != AV_HWDEVICE_TYPE_VAAPI && type != AV_HWDEVICE_TYPE_CUDA) return 1;
    if (!device && type == AV_HWDEVICE_TYPE_VAAPI) device = "/dev/dri/renderD128";
    const AVCodec* codec = avcodec_find_decoder(AV_CODEC_ID_H264);
    AVCodecContext* ctx = avcodec_alloc_context3(codec);
    AVPacket* pkt = av_packet_alloc();
    AVFrame* hw = av_frame_alloc();
    AVFrame* cpu = av_frame_alloc();
    int rc = 1;
    if (!codec || !ctx || !pkt || !hw || !cpu || av_new_packet(pkt, sizeof(sample)) < 0) goto done;
    memcpy(pkt->data, sample, sizeof(sample));
    ctx->thread_count = 1;
    ctx->get_format = select_hw;
    if (av_hwdevice_ctx_create(&ctx->hw_device_ctx, type, device, NULL, 0) < 0 ||
        avcodec_open2(ctx, codec, NULL) < 0 || avcodec_send_packet(ctx, pkt) < 0 ||
        avcodec_receive_frame(ctx, hw) < 0 || !hw->hw_frames_ctx ||
        av_hwframe_transfer_data(cpu, hw, 0) < 0 || cpu->width != 320 || cpu->height != 240 ||
        !cpu->data[0] || abs(cpu->data[0][0] - 81) > 5) goto done;
    rc = 0;
done:
    av_frame_free(&cpu);
    av_frame_free(&hw);
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
    return rc;
}

static int check_freerdp(void) {
    H264_CONTEXT* decoder = h264_context_new(FALSE);
    if (!decoder) return 1;
    BYTE data[sizeof(sample)+AV_INPUT_BUFFER_PADDING_SIZE] = {0};
    memcpy(data, sample, sizeof(sample));
    BYTE output[320*240*4] = {0};
    RECTANGLE_16 rect = {0,0,320,240};
    int ok = h264_context_set_option(decoder,H264_CONTEXT_OPTION_HW_ACCEL,TRUE) &&
        h264_context_reset(decoder,320,240) &&
        avc420_decompress(decoder,data,sizeof(sample),output,PIXEL_FORMAT_BGRX32,
                          320*4,320,240,&rect,1) >= 0;
    for (size_t i=0; ok && i<sizeof(output); i+=4)
        ok = output[i]<70 && output[i+1]<70 && output[i+2]>180;
    h264_context_free(decoder);
    return !ok;
}
#endif

int rdp_manager_probe_h264(void) {
    const struct rlimit zero = {0,0};
    setrlimit(RLIMIT_CORE, &zero);
    prctl(PR_SET_PDEATHSIG, SIGKILL);
#ifdef RDPM_HAVE_FFMPEG
    const char* build = freerdp_get_build_config();
    if (build && strstr(build,"WITH_FFMPEG_HWACCEL=ON") && !check_device())
        return check_freerdp();
#endif
    return 1;
}
