/* Hands the microphone's sound over in pieces of 1024 samples. A file of its own, because the phone page allows no inline code. */
class PhoneMic extends AudioWorkletProcessor {
  constructor() {
    super();
    this.kept = new Float32Array(1024);
    this.n = 0;
  }
  process(inputs) {
    const ch = inputs[0]?.[0];
    if (!ch) return true;
    for (let i = 0; i < ch.length; i++) {
      this.kept[this.n++] = ch[i];
      if (this.n < 1024) continue;
      this.port.postMessage(this.kept, [this.kept.buffer]);
      this.kept = new Float32Array(1024);
      this.n = 0;
    }
    return true;
  }
}
registerProcessor("tm-phone-mic", PhoneMic);
