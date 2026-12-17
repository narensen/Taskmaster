// Exercise the phone's codec on Linux without a microphone or Android device.
#include "voice_opus.hpp"
#include <cstdio>
#include <string_view>

int main(int argc, char **argv) {
    VoiceOpus codec;
    if (argc != 2 || !codec.init()) return 1;
    int16_t pcm[VoiceOpus::samples];
    unsigned char wire[VoiceOpus::bytes];
    if (std::string_view(argv[1]) == "encode") {
        while (fread(pcm, sizeof(pcm), 1, stdin) == 1)
            if (!codec.encode(pcm, wire) || fwrite(wire, sizeof(wire), 1, stdout) != 1) return 2;
    } else {
        while (fread(wire, sizeof(wire), 1, stdin) == 1)
            if (!codec.decode(wire, pcm) || fwrite(pcm, sizeof(pcm), 1, stdout) != 1) return 3;
    }
    return ferror(stdin) ? 4 : 0;
}
