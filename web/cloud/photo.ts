const LONGEST = 2000;
const MAX_BYTES = 8 * 1024 * 1024;

/** Sending it again would not help. */
export class TooBig extends Error {}
/** The small picture on its tile, sharp on a screen with three dots to a pixel. */
const TILE = 216;

const read = (file: Blob) =>
  new Promise<string>((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result).split(",")[1] ?? "");
    r.onerror = () => reject(new Error("Couldn’t read that file."));
    r.readAsDataURL(file);
  });

function drawn(picture: ImageBitmap, width: number, height: number, fill = false): HTMLCanvasElement {
  const canvas = Object.assign(document.createElement("canvas"), { width: Math.round(width), height: Math.round(height) });
  const by = fill ? Math.max(width / picture.width, height / picture.height) : width / picture.width;
  const [w, h] = [picture.width * by, picture.height * by];
  const pen = canvas.getContext("2d")!;
  pen.imageSmoothingQuality = "high";
  pen.drawImage(picture, (width - w) / 2, (height - h) / 2, w, h);
  return canvas;
}

/** A file ready to send. A photo is made smaller first: a phone's camera takes far more than a bot can use. `seen` gets its small picture as soon as there is one. */
export async function packed(file: File, seen?: (tile: string) => void): Promise<{ name: string; data: string }> {
  if (/^image\/(jpeg|png|webp|heic|heif)$/.test(file.type)) {
    try {
      const picture = await createImageBitmap(file, { imageOrientation: "from-image" });
      seen?.(drawn(picture, TILE, TILE, true).toDataURL("image/jpeg", 0.8));
      const by = Math.min(1, LONGEST / Math.max(picture.width, picture.height));
      if (by < 1 || file.type !== "image/png") {
        const canvas = drawn(picture, picture.width * by, picture.height * by);
        picture.close();
        const small = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/jpeg", 0.86));
        if (small) return { name: file.name.replace(/\.\w+$/, "") + ".jpg", data: await read(small) };
      }
    } catch {
      // Sent as it is.
    }
  }
  if (file.size > MAX_BYTES) throw new TooBig("This file is over 8 MB, the most a phone can send.");
  return { name: file.name, data: await read(file) };
}
