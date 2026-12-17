// Single-use Linux worker for the pinned moshi.cpp shared library.
// stdin/stdout: 80 ms of 24 kHz mono PCM or four 20 ms Opus packets per tick.
#include "voice_opus.hpp"
#include <string_view>
#include <algorithm>
#include <array>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <unistd.h>
#include <moshi/moshi.h>

extern "C" {
// Stable libsonic C ABI, supplied by the distro's libsonic0.
struct sonicStreamStruct;
using sonicStream = sonicStreamStruct *;
sonicStream sonicCreateStream(int, int);
int sonicWriteShortToStream(sonicStream, short *, int);
int sonicReadShortFromStream(sonicStream, short *, int);
int sonicSamplesAvailable(sonicStream);
void sonicSetSpeed(sonicStream, float);
void ggml_backend_load_all();
ggml_backend *ggml_backend_init_by_name(const char *, const char *);
}

int main(int argc, char **argv) {
    const bool opus = argc == 2 && std::string_view(argv[1]) == "--opus";
    VoiceOpus transport;
    if (opus && !transport.init()) return 13;
    // Reserve the pipe for binary audio even if a backend writes to stdout.
    FILE *out = fdopen(dup(STDOUT_FILENO), "wb");
    if (!out || dup2(STDERR_FILENO, STDOUT_FILENO) < 0) return 1;
    srand(time(nullptr));
    ggml_backend_load_all();
    auto gpu = ggml_backend_init_by_name("CUDA0", nullptr);
    auto cpu = ggml_backend_init_by_name("CPU", nullptr);
    if (!gpu || !cpu) return 2;

    const std::string root = "Codes4Fun/personaplex-7b-v1-q4_k-GGUF/";
    moshi_config_t cfg{};
    if (moshi_get_config(&cfg, (root + "personaplex-config.json").c_str())) return 3;
    cfg.context = 1024;
    auto ctx = moshi_alloc(gpu, cpu);
    auto model = moshi_lm_from_files(ctx, &cfg, (root + cfg.moshi_name).c_str());
    if (!model) return 4;
    auto gen = moshi_lm_generator(model);
    auto tokenizer = tokenizer_alloc((root + cfg.tokenizer_name).c_str(), cfg.cross_attention);
    auto codec = mimi_alloc(ctx, (root + cfg.mimi_name).c_str(), 8);
    if (!codec || mimi_frame_size(codec) != 1920 || moshi_lm_load(model)) return 5;
    auto encoder = mimi_encode_alloc_context(codec);
    auto decoder = mimi_decode_alloc_context(codec);
    if (moshi_lm_personaplex_load_voice(ctx, gen, (root + "voices/NATF0.gguf").c_str())) return 6;
    moshi_lm_personaplex_system_prompt(ctx, gen, tokenizer,
        "You are Taskmaster, a friendly voice companion. Talk naturally in concise English. "
        "You can only talk. You cannot perform actions or access devices.");
    moshi_lm_start(ctx, gen, 0.8f, 0.7f);

    std::array<int16_t, 1920> pcm{};
    std::array<float, 1920> audio{};
    std::vector<int16_t> codes(8);
    int text = 0;
    auto step = [&]() {
        std::transform(pcm.begin(), pcm.end(), audio.begin(), [](int16_t x) { return x / 32768.f; });
        mimi_encode_send(encoder, audio.data());
        mimi_encode_receive(encoder, codes.data());
        moshi_lm_send2(gen, codes);
        if (moshi_lm_receive(gen, text, codes)) {
            mimi_decode_send(decoder, codes.data());
            mimi_decode_receive(decoder, audio.data());
            std::transform(audio.begin(), audio.end(), pcm.begin(), [](float x) {
                return static_cast<int16_t>(std::clamp(x, -1.f, 1.f) * 32767.f);
            });
        } else {
            pcm.fill(0);
        }
    };
    // Warm up before opening the mic. Never feed speaker output into the encoder.
    step();
    if (fwrite(opus ? "OPUS1" : "READY", 1, 5, out) != 5 || fflush(out)) return 7;

    // Pitch-preserving time stretching keeps capture and playback on the same clock.
    // Faster hardware can opt into the original 12.5 model steps/s.
    const bool native = std::getenv("TM_PERSONAPLEX_NATIVE_RATE") != nullptr;
    auto input = sonicCreateStream(24000, 1);
    auto output = sonicCreateStream(24000, 1);
    if (!input || !output) return 8;
    float ratio = 1.5f;
    float estimate_ms = 96.f;
    sonicSetSpeed(input, ratio);
    sonicSetSpeed(output, 1.f / ratio);
    constexpr int frame = 1920;
    unsigned char wire[VoiceOpus::bytes];
    void *buffer = opus ? static_cast<void *>(wire) : static_cast<void *>(pcm.data());
    const size_t size = opus ? sizeof(wire) : sizeof(pcm);
    while (fread(buffer, size, 1, stdin) == 1) {
        if (opus && !transport.decode(wire, pcm.data())) return 14;
        if (native) {
            step();
        } else {
            if (!sonicWriteShortToStream(input, pcm.data(), frame)) return 9;
            if (sonicSamplesAvailable(input) >= frame) {
                if (sonicReadShortFromStream(input, pcm.data(), frame) != frame) return 10;
                const auto started = std::chrono::steady_clock::now();
                step();
                // One constant-space timing update per inference. Track throttling
                // without letting individual slow ticks change the voice abruptly.
                const std::chrono::duration<float, std::milli> elapsed = std::chrono::steady_clock::now() - started;
                estimate_ms += (elapsed.count() - estimate_ms) * 0.10f;
                const float target = std::clamp(estimate_ms / 64.f, 1.15f, 1.95f);
                ratio += std::clamp(target - ratio, -0.01f, 0.04f);
                sonicSetSpeed(input, ratio);
                if (!sonicWriteShortToStream(output, pcm.data(), frame)) return 11;
            }
            // Small rate correction prevents accumulated rounding from building a queue.
            const int queued = sonicSamplesAvailable(output);
            sonicSetSpeed(output, (queued > 3 * frame ? 1.05f : 1.f) / ratio);
            const int got = sonicReadShortFromStream(output, pcm.data(), frame);
            std::fill(pcm.begin() + got, pcm.end(), 0);
        }
        if (opus && !transport.encode(pcm.data(), wire)) return 15;
        if (fwrite(buffer, size, 1, out) != 1 || fflush(out)) return 12;
    }
    return 0;
}
