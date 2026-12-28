/* The VP8 decoder of the libvpx inside libwebrtc, behind three calls (src/video_vp8.rs): the headers are the ones
 * that come with that libwebrtc, so the structures always match the code. */
#include <stdlib.h>
#include "vpx/vp8dx.h"
#include "vpx/vpx_decoder.h"

void *gnobbi_vp8_open(void) {
  vpx_codec_ctx_t *codec = calloc(1, sizeof *codec);
  if (codec && vpx_codec_dec_init(codec, vpx_codec_vp8_dx(), NULL, 0) != VPX_CODEC_OK) {
    free(codec);
    codec = NULL;
  }
  return codec;
}

void gnobbi_vp8_close(void *codec) {
  vpx_codec_destroy(codec);
  free(codec);
}

/* 1: a picture (valid until the next call), 0: nothing to show, -1: damaged. */
int gnobbi_vp8_decode(void *codec, const uint8_t *data, unsigned int size, const uint8_t *planes[3], int strides[3],
                      unsigned int *width, unsigned int *height) {
  if (vpx_codec_decode(codec, data, size, NULL, 0) != VPX_CODEC_OK) return -1;
  vpx_codec_iter_t iter = NULL;
  const vpx_image_t *image = vpx_codec_get_frame(codec, &iter);
  if (!image) return 0;
  if (image->fmt != VPX_IMG_FMT_I420) return -1;
  for (int i = 0; i < 3; i++) {
    planes[i] = image->planes[i];
    strides[i] = image->stride[i];
  }
  *width = image->d_w;
  *height = image->d_h;
  return 1;
}
