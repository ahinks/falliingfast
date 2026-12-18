#include "freefall-tray/src/voice.h"

#include <QtCore/QElapsedTimer>
#include <QtCore/QObject>
#include <QtMultimedia/QAudioDevice>
#include <QtMultimedia/QAudioFormat>
#include <QtMultimedia/QAudioSource>
#include <QtMultimedia/QMediaDevices>
#include <QtTextToSpeech/QTextToSpeech>

#include <algorithm>
#include <limits>
#include <memory>
#include <optional>

namespace freefall {

namespace {

// What one push to talk may record, in seconds: more is dropped.
constexpr int kMaxSeconds = 120;

struct Mic {
  std::unique_ptr<QAudioSource> source;
  QIODevice* io = nullptr;
  QByteArray data;
  qsizetype limit = 0;
  bool full = false;
};

std::optional<rust::Fn<void()>> onFull;

// Heap state, so nothing here is destroyed after the application is gone.
Mic* mic = nullptr;
QAudioFormat micFormat;

int kindOf(QAudioFormat::SampleFormat format)
{
  switch (format) {
    case QAudioFormat::UInt8:
      return 0;
    case QAudioFormat::Int32:
      return 2;
    case QAudioFormat::Float:
      return 3;
    default:
      return 1;
  }
}

struct Speech {
  std::unique_ptr<QTextToSpeech> engine;
  bool speaking = false;
  bool ever = false;
  QElapsedTimer sinceEnd;
};

Speech* speech = nullptr;

} // namespace

QString voiceMicOpen()
{
  if (mic != nullptr) {
    return QString();
  }
  const QAudioDevice device = QMediaDevices::defaultAudioInput();
  if (device.isNull()) {
    return QStringLiteral("No microphone found.");
  }
  QAudioFormat wanted;
  wanted.setSampleRate(24000);
  wanted.setChannelCount(1);
  wanted.setSampleFormat(QAudioFormat::Int16);
  micFormat = device.isFormatSupported(wanted) ? wanted : device.preferredFormat();
  auto state = std::make_unique<Mic>();
  state->source = std::make_unique<QAudioSource>(device, micFormat);
  state->io = state->source->start();
  if (state->io == nullptr || state->source->error() != QAudio::NoError) {
    return QStringLiteral("The microphone could not be opened.");
  }
  state->limit = qsizetype(micFormat.bytesPerFrame()) * micFormat.sampleRate() * kMaxSeconds;
  Mic* raw = state.get();
  // The audio is read as it arrives; the source's own buffer is small.
  QObject::connect(raw->io, &QIODevice::readyRead, raw->source.get(), [raw]() {
    const QByteArray chunk = raw->io->readAll();
    if (raw->data.size() < raw->limit) {
      raw->data.append(chunk.left(raw->limit - raw->data.size()));
    }
    if (raw->data.size() >= raw->limit && !raw->full) {
      // The longest recording: the microphone is closed, not just ignored.
      raw->full = true;
      raw->source->stop();
      if (onFull) {
        (*onFull)();
      }
    }
  });
  mic = state.release();
  return QString();
}

QByteArray voiceMicClose()
{
  if (mic == nullptr) {
    return QByteArray();
  }
  std::unique_ptr<Mic> state(mic);
  mic = nullptr;
  if (state->io != nullptr && !state->full) {
    state->data.append(state->io->readAll().left(state->limit - state->data.size()));
  }
  state->source->stop();
  return state->data;
}

std::int32_t voiceMicRate()
{
  return micFormat.sampleRate();
}

std::int32_t voiceMicChannels()
{
  return micFormat.channelCount();
}

std::int32_t voiceMicKind()
{
  return kindOf(micFormat.sampleFormat());
}

void voiceOnMicFull(rust::Fn<void()> callback)
{
  onFull = callback;
}

bool voiceSay(const QString& text)
{
  if (speech == nullptr) {
    speech = new Speech;
    speech->engine = std::make_unique<QTextToSpeech>();
    Speech* s = speech;
    QObject::connect(s->engine.get(), &QTextToSpeech::stateChanged, s->engine.get(),
                     [s](QTextToSpeech::State state) {
                       const bool now = state == QTextToSpeech::Speaking;
                       if (s->speaking && !now) {
                         s->sinceEnd.start();
                         s->ever = true;
                       }
                       s->speaking = now;
                     });
  }
  if (speech->engine->state() == QTextToSpeech::Error) {
    return false;
  }
  speech->engine->stop();
  speech->engine->say(text);
  return true;
}

void voiceStopSpeaking()
{
  if (speech != nullptr) {
    speech->engine->stop();
  }
}

std::int64_t voiceIdleMs()
{
  constexpr std::int64_t never = std::numeric_limits<std::int32_t>::max();
  if (speech == nullptr) {
    return never;
  }
  if (speech->speaking) {
    return -1;
  }
  return speech->ever ? speech->sinceEnd.elapsed() : never;
}

} // namespace freefall
