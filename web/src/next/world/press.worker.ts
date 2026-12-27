/** Turns a strip of pictures into a file. It takes 25 ms, which the page's own thread would show as a hitch. */
self.onmessage = async (e: MessageEvent<ImageBitmap>) => {
  const strip = e.data;
  const canvas = new OffscreenCanvas(strip.width, strip.height);
  canvas.getContext("2d")!.drawImage(strip, 0, 0);
  strip.close();
  self.postMessage(await canvas.convertToBlob({ type: "image/webp", quality: 0.92 }));
};
