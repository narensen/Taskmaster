#include <jni.h>
#include <new>
#include "voice_opus.hpp"

#define JNI_METHOD(name) Java_com_taskmaster_localvoice_VoiceOpus_##name
extern "C" JNIEXPORT jlong JNICALL JNI_METHOD(create)(JNIEnv *, jobject) {
    auto codec = new (std::nothrow) VoiceOpus;
    if (codec && codec->init()) return reinterpret_cast<jlong>(codec);
    delete codec;
    return 0;
}
extern "C" JNIEXPORT void JNICALL JNI_METHOD(destroy)(JNIEnv *, jobject, jlong handle) {
    delete reinterpret_cast<VoiceOpus *>(handle);
}
extern "C" JNIEXPORT jboolean JNICALL JNI_METHOD(convert)(
    JNIEnv *env, jobject, jlong handle, jboolean encode, jbyteArray input, jbyteArray output) {
    auto codec = reinterpret_cast<VoiceOpus *>(handle);
    int16_t pcm[VoiceOpus::samples];
    unsigned char wire[VoiceOpus::bytes];
    const jsize src = encode ? sizeof(pcm) : sizeof(wire);
    const jsize dst = encode ? sizeof(wire) : sizeof(pcm);
    if (!codec || env->GetArrayLength(input) != src || env->GetArrayLength(output) != dst) return false;
    auto audio = reinterpret_cast<jbyte *>(pcm);
    auto packets = reinterpret_cast<jbyte *>(wire);
    env->GetByteArrayRegion(input, 0, src, encode ? audio : packets);
    if (!(encode ? codec->encode(pcm, wire) : codec->decode(wire, pcm))) return false;
    env->SetByteArrayRegion(output, 0, dst, encode ? packets : audio);
    return true;
}
