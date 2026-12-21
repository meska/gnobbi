// C boundary of the Apple 26 transcription backend (SpeechAnalyzer + SpeechTranscriber).
// Exactly three functions. Audio crosses as a raw float pointer and is copied into an
// in-memory AVAudioPCMBuffer: no URL, no file. `locale` is a BCP-47 tag; NULL or "" = system locale.
#ifndef GNOBBI_STT_H
#define GNOBBI_STT_H
#include <stddef.h>
#include <stdint.h>

// Availability codes.
#define GNOBBI_STT_READY 0
#define GNOBBI_STT_NEEDS_ASSET 1
#define GNOBBI_STT_UNSUPPORTED 2
// transcribe / install result codes (0 = ok).
#define GNOBBI_STT_ERR_UNSUPPORTED 1
#define GNOBBI_STT_ERR_NEEDS_ASSET 2
#define GNOBBI_STT_ERR_CANCELLED 3
#define GNOBBI_STT_ERR_ENGINE 4

// Blocking. Never prompts and never downloads.
int32_t gnobbi_stt_availability(const char *locale);

// Blocking. Call only after the user's explicit consent. `cancel` points at a byte that,
// once non-zero, aborts the install. `progress` gets 0..1 and may be NULL.
int32_t gnobbi_stt_install(const char *locale, const uint8_t *cancel,
                           void (*progress)(void *ctx, double fraction), void *ctx);

// Blocking. `on_text` receives each final segment as UTF-8 (valid only during the call).
int32_t gnobbi_stt_transcribe(const float *pcm, size_t len, int32_t rate, const char *locale,
                              const uint8_t *cancel,
                              void (*on_text)(void *ctx, const uint8_t *utf8, size_t len), void *ctx);
#endif
