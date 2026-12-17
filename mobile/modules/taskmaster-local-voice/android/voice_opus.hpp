#pragma once
#include <opus.h>
#include <cstdint>

// One call x 12.5 ticks/s. Fixed-size packets, no allocation on the audio path.
class VoiceOpus {
    OpusEncoder *encoder = nullptr;
    OpusDecoder *decoder = nullptr;
public:
    static constexpr int samples = 1920, bytes = 320;
    VoiceOpus() = default;
    VoiceOpus(const VoiceOpus &) = delete;
    VoiceOpus &operator=(const VoiceOpus &) = delete;
    ~VoiceOpus() {
        if (encoder) opus_encoder_destroy(encoder);
        if (decoder) opus_decoder_destroy(decoder);
    }
    bool init() {
        int error;
        encoder = opus_encoder_create(24000, 1, OPUS_APPLICATION_VOIP, &error);
        decoder = opus_decoder_create(24000, 1, &error);
        return encoder && decoder &&
            opus_encoder_ctl(encoder, OPUS_SET_BITRATE(32000)) == OPUS_OK &&
            opus_encoder_ctl(encoder, OPUS_SET_VBR(0)) == OPUS_OK;
    }
    bool encode(const int16_t *pcm, unsigned char *wire) {
        for (int i = 0; i < 4; ++i)
            if (opus_encode(encoder, pcm + 480*i, 480, wire + 80*i, 80) != 80) return false;
        return true;
    }
    bool decode(const unsigned char *wire, int16_t *pcm) {
        for (int i = 0; i < 4; ++i)
            if (opus_decode(decoder, wire + 80*i, 80, pcm + 480*i, 480, 0) != 480) return false;
        return true;
    }
};
