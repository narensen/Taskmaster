import { Application, createDecoder, createEncoder } from "libopus-wasm";
import type { TaskmasterClient } from "../../mobile/src/transport/client";

const encode = (data: ArrayBuffer) =>
  btoa(String.fromCharCode(...new Uint8Array(data)));
const decode = (data: string) =>
  Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
function iv(direction: number, seq: number) {
  const bytes = new Uint8Array(12);
  bytes[0] = direction;
  new DataView(bytes.buffer).setBigUint64(4, BigInt(seq));
  return bytes;
}

// Each 80 ms model tick carries four 20 ms mono packets. Only one audio graph
// owns the microphone. Bound latency even when the remote machine falls behind.
export function call(
  client: TaskmasterClient,
  status: (message: string) => void,
  ended: (message: string) => void,
) {
  let stopped = false,
    ready = false,
    sent = 0,
    received = 0,
    pending = 0;
  let socket: WebSocket | undefined, microphone: MediaStream | undefined;
  let audio: AudioContext | undefined,
    processor: ScriptProcessorNode | undefined;
  let encoder: Awaited<ReturnType<typeof createEncoder>> | undefined;
  let decoder: Awaited<ReturnType<typeof createDecoder>> | undefined;
  let heartbeat = 0,
    deadline = 0,
    next = 0;
  let send: ((data: Uint8Array<ArrayBuffer>) => Promise<void>) | undefined;
  const hide = () => {
    if (document.hidden) stop("Call ended");
  };
  const fail = () =>
    stop("Call interrupted. Check your computer and Realtime connection.");
  function stop(reason = "") {
    if (stopped) return;
    stopped = true;
    clearInterval(heartbeat);
    clearTimeout(deadline);
    document.removeEventListener("visibilitychange", hide);
    microphone?.getTracks().forEach((t) => t.stop());
    processor?.disconnect();
    void audio?.close();
    encoder?.free();
    decoder?.free();
    const ws = socket;
    if (ws?.readyState === WebSocket.OPEN && send) {
      void send(new Uint8Array())
        .catch(() => {})
        .finally(() => ws.close());
    } else ws?.close();
    if (reason) ended(reason);
  }
  function watch(ms: number) {
    clearTimeout(deadline);
    deadline = window.setTimeout(fail, ms);
  }
  function capture(ctx: AudioContext, stream: MediaStream) {
    const source = ctx.createMediaStreamSource(stream);
    const frame = new Float32Array(480);
    let wire = new Uint8Array(320),
      pos = 0,
      offset = 0;
    processor = ctx.createScriptProcessor(1024, 1, 1);
    processor.onaudioprocess = (e) => {
      if (stopped || !ready || !encoder || !send) return;
      try {
        const pcm = e.inputBuffer.getChannelData(0);
        for (let i = 0; i < pcm.length; i++) {
          frame[pos++] = pcm[i]!;
          if (pos !== 480) continue;
          pos = 0;
          const packet = encoder.encodeFloat(frame);
          if (packet.length !== 80) return fail();
          wire.set(packet, offset);
          offset += packet.length;
          if (offset === 320) {
            if (++pending > 12) return fail();
            void send(wire).catch(fail);
            wire = new Uint8Array(320);
            offset = 0;
          }
        }
      } catch {
        fail();
      }
    };
    source.connect(processor);
    processor.connect(ctx.destination);
  }
  async function begin() {
    status("Connecting to your computer…");
    document.addEventListener("visibilitychange", hide);
    watch(125000);
    const ctx = (audio = new AudioContext({ sampleRate: 24000 }));
    await ctx.resume();
    const keys = await crypto.subtle.generateKey(
      { name: "ECDH", namedCurve: "P-256" },
      false,
      ["deriveBits"],
    );
    if (stopped) return;
    const offer = await client.cloudVoiceOffer(
      encode(await crypto.subtle.exportKey("raw", keys.publicKey)),
    );
    if (stopped) return;
    const peer = await crypto.subtle.importKey(
      "raw",
      decode(offer.publicKey),
      { name: "ECDH", namedCurve: "P-256" },
      false,
      [],
    );
    const bits = await crypto.subtle.deriveBits(
      { name: "ECDH", public: peer },
      keys.privateKey,
      256,
    );
    const key = await crypto.subtle.importKey(
      "raw",
      await crypto.subtle.digest("SHA-256", bits),
      "AES-GCM",
      false,
      ["encrypt", "decrypt"],
    );
    const enc = await createEncoder({
      channels: 1,
      sampleRate: 24000,
      application: Application.Voip,
      bitrate: 32000,
      frameSize: 480,
      vbr: false,
    });
    if (stopped) {
      enc.free();
      return;
    }
    encoder = enc;
    const dec = await createDecoder({ channels: 1, sampleRate: 24000 });
    if (stopped) {
      dec.free();
      return;
    }
    decoder = dec;
    const ws = (socket = new WebSocket(offer.endpoint));
    function post(
      event: string,
      payload: object,
      ref: string,
      topic = offer.topic,
    ) {
      ws.send(JSON.stringify({ topic, event, payload, ref }));
    }
    let outgoing = Promise.resolve();
    send = (data) => {
      const n = ++sent;
      outgoing = outgoing.then(async () => {
        const bytes = await crypto.subtle.encrypt(
          { name: "AES-GCM", iv: iv(0, n) },
          key,
          data,
        );
        post(
          "broadcast",
          {
            type: "broadcast",
            event: "mic",
            payload: { n, data: encode(bytes) },
          },
          String(n),
        );
      });
      return outgoing;
    };
    ws.onopen = () => {
      post(
        "phx_join",
        { config: { broadcast: { self: false, ack: false }, private: false } },
        "join",
      );
      heartbeat = window.setInterval(
        () => post("heartbeat", {}, "beat", "phoenix"),
        18000,
      );
    };
    ws.onerror = ws.onclose = fail;
    let incoming = Promise.resolve();
    ws.onmessage = (event) => {
      incoming = incoming
        .then(async () => {
          if (
            stopped ||
            typeof event.data !== "string" ||
            event.data.length > 8192
          )
            return;
          const msg = JSON.parse(event.data);
          if (msg.topic !== offer.topic) return;
          if (msg.event === "phx_reply" && msg.ref === "join") {
            if (msg.payload.status !== "ok") return fail();
            status("Loading PersonaPlex…");
            return send!(new TextEncoder().encode("start"));
          }
          if (msg.event !== "broadcast" || msg.payload.event !== "speaker")
            return;
          const { n, data } = msg.payload.payload;
          if (!Number.isSafeInteger(n) || n <= received) return;
          const plain = await crypto.subtle
            .decrypt({ name: "AES-GCM", iv: iv(1, n) }, key, decode(data))
            .catch(() => null);
          if (!plain || stopped) return;
          received = n;
          if (plain.byteLength !== 320) {
            if (ready || new TextDecoder().decode(plain) !== "opus-v1")
              return stop(
                "Call ended. Check available GPU memory on your computer.",
              );
            status("Allow microphone access…");
            const stream = await navigator.mediaDevices.getUserMedia({
              audio: {
                channelCount: 1,
                echoCancellation: true,
                noiseSuppression: true,
              },
            });
            if (stopped) {
              stream.getTracks().forEach((t) => t.stop());
              return;
            }
            microphone = stream;
            ready = true;
            status("Listening · Speak anytime");
            watch(10000);
            capture(ctx, stream);
            return;
          }
          if (!ready || !pending) return fail();
          pending--;
          watch(10000);
          const buffer = ctx.createBuffer(1, 1920, 24000);
          for (let i = 0; i < 4; i++) {
            const samples = dec.decodeFloat(new Uint8Array(plain, 80 * i, 80));
            if (samples.length !== 480) return fail();
            buffer.getChannelData(0).set(samples, 480 * i);
          }
          const node = ctx.createBufferSource();
          node.buffer = buffer;
          node.connect(ctx.destination);
          next = Math.max(ctx.currentTime + 0.02, next);
          if (next > ctx.currentTime + 1) return fail();
          node.start(next);
          next += 0.08;
        })
        .catch(fail);
    };
  }
  void begin().catch((e) =>
    stop(e instanceof Error ? e.message : "Could not start a voice call."),
  );
  return stop;
}
