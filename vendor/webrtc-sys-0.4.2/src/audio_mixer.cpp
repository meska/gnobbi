/*
 * Copyright 2025 LiveKit, Inc.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

#include "livekit/audio_mixer.h"

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <iostream>
#include <map>
#include <memory>
#include <set>

#include "api/audio/audio_frame.h"
#include "api/audio/audio_mixer.h"
#include "modules/audio_mixer/audio_mixer_impl.h"
#include "rtc_base/ref_counted_object.h"
#include "system_wrappers/include/clock.h"
#include "webrtc-sys/src/audio_mixer.rs.h"

namespace livekit_ffi {
namespace {

// Gnobbi: WebRTC plays a remote stream as soon as it exists, so also what arrived before the
// application put a decryptor on it. Here every stream starts closed.
constexpr int64_t kClosed = INT64_MAX;

int64_t now_us() {
  // The clock of RtpPacketInfo::receive_time().
  return webrtc::Clock::GetRealTimeClock()->CurrentTime().us();
}

// Gnobbi: factor on the mix that goes to the output (and to the echo canceller).
std::atomic<float> playout_gain{1.0f};

class GatedSource;
// The live streams, to find one by SSRC. Never taken on the audio thread. Never freed: a
// source may outlive static destructors.
webrtc::Mutex& gate_mutex = *new webrtc::Mutex;
std::set<GatedSource*>& gate_sources = *new std::set<GatedSource*>;

// Lives from AddSource() to RemoveSource(), and so does the permission: a stream that is added
// again is closed again.
class GatedSource : public webrtc::AudioMixer::Source {
 public:
  explicit GatedSource(webrtc::AudioMixer::Source* inner)
      : inner_(inner), ssrc_(static_cast<uint32_t>(inner->Ssrc())) {
    webrtc::MutexLock lock(&gate_mutex);
    // A second stream with the SSRC of an open one: we cannot tell which one was accepted.
    for (GatedSource* other : gate_sources)
      if (other->ssrc_ == ssrc_) other->close();
    gate_sources.insert(this);
  }
  ~GatedSource() override {
    webrtc::MutexLock lock(&gate_mutex);
    gate_sources.erase(this);
  }

  uint32_t ssrc() const { return ssrc_; }
  void close() { open_since_us_ = kClosed; }
  void open() {
    int64_t closed = kClosed;
    open_since_us_.compare_exchange_strong(closed, now_us());
  }

  AudioFrameInfo GetAudioFrameWithInfo(int sample_rate_hz,
                                       webrtc::AudioFrame* frame) override {
    // Always pull: it drains the jitter buffer and feeds the sinks of the track.
    const AudioFrameInfo info =
        inner_->GetAudioFrameWithInfo(sample_rate_hz, frame);
    const int64_t since = open_since_us_;
    const bool was_fresh = fresh_;
    bool old = since == kClosed;
    for (const auto& packet : frame->packet_infos_)
      old |= packet.receive_time().us() <= since;
    if (old) {
      fresh_ = false;
    } else if (!frame->packet_infos_.empty()) {
      fresh_ = true;
    }
    // Concealment made out of old audio carries no packet info: wait for a fresh packet.
    // NetEq may still hold up to 10 ms of old audio: the first fresh frame is muted too.
    if (!fresh_ || !was_fresh) {
      frame->Mute();
      return AudioFrameInfo::kMuted;
    }
    return info;
  }
  int Ssrc() const override { return inner_->Ssrc(); }
  int PreferredSampleRate() const override {
    return inner_->PreferredSampleRate();
  }

 private:
  webrtc::AudioMixer::Source* const inner_;
  const uint32_t ssrc_;
  std::atomic<int64_t> open_since_us_{kClosed};
  bool fresh_ = false;  // audio thread only
};

// AudioMixerImpl sees only the gated sources. Its RemoveSource() waits for the mix in progress,
// so a gated source can be freed right after it.
class GatedMixer : public webrtc::AudioMixer {
 public:
  bool AddSource(Source* source) override {
    webrtc::MutexLock lock(&mutex_);
    if (sources_.count(source)) return false;
    auto gated = std::make_unique<GatedSource>(source);
    if (!mixer_->AddSource(gated.get())) return false;
    sources_.emplace(source, std::move(gated));
    return true;
  }
  void RemoveSource(Source* source) override {
    webrtc::MutexLock lock(&mutex_);
    auto it = sources_.find(source);
    if (it == sources_.end()) return;
    mixer_->RemoveSource(it->second.get());
    sources_.erase(it);
  }
  void Mix(size_t number_of_channels, webrtc::AudioFrame* frame) override {
    mixer_->Mix(number_of_channels, frame);
    const float gain = playout_gain;
    if (gain == 1.0f || frame->muted()) return;
    int16_t* data = frame->mutable_data();
    const size_t n = frame->samples_per_channel() * frame->num_channels();
    for (size_t i = 0; i < n; ++i)
      data[i] = static_cast<int16_t>(std::clamp(data[i] * gain, -32768.0f, 32767.0f));
  }

 private:
  webrtc::scoped_refptr<webrtc::AudioMixerImpl> mixer_ =
      webrtc::AudioMixerImpl::Create();
  webrtc::Mutex mutex_;
  std::map<Source*, std::unique_ptr<GatedSource>> sources_;
};

}  // namespace

void set_playout_gain(float gain) {
  playout_gain = gain;
}

webrtc::scoped_refptr<webrtc::AudioMixer> create_gated_mixer() {
  return webrtc::make_ref_counted<GatedMixer>();
}

size_t allow_remote_audio(uint32_t ssrc) {
  webrtc::MutexLock lock(&gate_mutex);
  GatedSource* match = nullptr;
  size_t count = 0;
  for (GatedSource* source : gate_sources) {
    if (source->ssrc() == ssrc) {
      match = source;
      ++count;
    }
  }
  // Two streams with one SSRC: we cannot tell which one was accepted.
  if (count == 1) match->open();
  return count;
}

AudioMixer::AudioMixer() {
  audio_mixer_ = webrtc::AudioMixerImpl::Create();
}

void AudioMixer::add_source(rust::Box<AudioMixerSourceWrapper> source) {
  auto native_source = std::make_shared<AudioMixerSource>(std::move(source));

  webrtc::MutexLock lock(&sources_mutex_);
  audio_mixer_->AddSource(native_source.get());
  sources_.push_back(native_source);
}

void AudioMixer::remove_source(int source_ssrc) {
  webrtc::MutexLock lock(&sources_mutex_);
  auto it = std::find_if(
      sources_.begin(), sources_.end(),
      [source_ssrc](const auto& s) { return s->Ssrc() == source_ssrc; });

  if (it != sources_.end()) {
    audio_mixer_->RemoveSource(it->get());
    sources_.erase(it);
  }
}

size_t AudioMixer::mix(size_t number_of_channels) {
  audio_mixer_->Mix(number_of_channels, &frame_);
  return frame_.num_channels() * frame_.samples_per_channel();
}

const int16_t* AudioMixer::data() const {
  return frame_.data();
}

std::unique_ptr<AudioMixer> create_audio_mixer() {
  return std::make_unique<AudioMixer>();
}

AudioMixerSource::AudioMixerSource(rust::Box<AudioMixerSourceWrapper> source)
    : source_(std::move(source)) {}

int AudioMixerSource::Ssrc() const {
  return source_->ssrc();
}

int AudioMixerSource::PreferredSampleRate() const {
  return source_->preferred_sample_rate();
}

webrtc::AudioMixer::Source::AudioFrameInfo
AudioMixerSource::GetAudioFrameWithInfo(int sample_rate,
                                        webrtc::AudioFrame* audio_frame) {
  NativeAudioFrame frame(audio_frame);

  livekit_ffi::AudioFrameInfo result =
      source_->get_audio_frame_with_info(sample_rate, frame);

  if (result == livekit_ffi::AudioFrameInfo::Normal) {
    return webrtc::AudioMixer::Source::AudioFrameInfo::kNormal;
  } else if (result == livekit_ffi::AudioFrameInfo::Muted) {
    return webrtc::AudioMixer::Source::AudioFrameInfo::kMuted;
  } else {
    return webrtc::AudioMixer::Source::AudioFrameInfo::kError;
  }
}

void NativeAudioFrame::update_frame(uint32_t timestamp,
                                    const int16_t* data,
                                    size_t samples_per_channel,
                                    int sample_rate_hz,
                                    size_t num_channels) {
  frame_->UpdateFrame(timestamp, data, samples_per_channel, sample_rate_hz,
                      webrtc::AudioFrame::SpeechType::kNormalSpeech,
                      webrtc::AudioFrame::VADActivity::kVadUnknown,
                      num_channels);
}

}  // namespace livekit_ffi
