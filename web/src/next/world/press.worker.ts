/** Turns a strip of pictures into a file. It takes 25 ms, which the page's own thread would show as a hitch. */
self.onmessage = async (e: MessageEvent<ImageData>) => {
  const canvas = new OffscreenCanvas(e.data.width, e.data.height);
  canvas.getContext("2d")!.putImageData(e.data, 0, 0);
  self.postMessage(await canvas.convertToBlob({ type: "image/webp", quality: 0.92 }));
};
