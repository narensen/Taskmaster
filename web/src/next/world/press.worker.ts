/** Turns a strip of pictures into a file. It takes 25 ms, which the page's own thread would show as a hitch. */
export interface PressRequest {
  width: number;
  height: number;
  buffer: ArrayBuffer;
}

let canvas: OffscreenCanvas | null = null;
let ctx: OffscreenCanvasRenderingContext2D | null = null;

self.onmessage = async (e: MessageEvent<PressRequest>) => {
  const { width, height, buffer } = e.data;
  if (!canvas) {
    canvas = new OffscreenCanvas(width, height);
    ctx = canvas.getContext("2d");
  } else if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  const img = new ImageData(new Uint8ClampedArray(buffer), width, height);
  ctx!.putImageData(img, 0, 0);
  self.postMessage(await canvas.convertToBlob({ type: "image/webp", quality: 0.92 }));
};
