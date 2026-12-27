const LONGEST = 2000;
const MAX_BYTES = 8 * 1024 * 1024;

const read = (file: Blob) =>
  new Promise<string>((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result).split(",")[1] ?? "");
    r.onerror = () => reject(new Error("Couldn’t read that file."));
    r.readAsDataURL(file);
  });

/** A file ready to send. A photo is made smaller first: a phone's camera takes far more than a bot can use. */
export async function packed(file: File): Promise<{ name: string; data: string }> {
  if (/^image\/(jpeg|png|webp|heic|heif)$/.test(file.type)) {
    try {
      const picture = await createImageBitmap(file, { imageOrientation: "from-image" });
      const by = Math.min(1, LONGEST / Math.max(picture.width, picture.height));
      if (by < 1 || file.type !== "image/png") {
        const canvas = document.createElement("canvas");
        canvas.width = Math.round(picture.width * by);
        canvas.height = Math.round(picture.height * by);
        canvas.getContext("2d")!.drawImage(picture, 0, 0, canvas.width, canvas.height);
        picture.close();
        const small = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/jpeg", 0.86));
        if (small) return { name: file.name.replace(/\.\w+$/, "") + ".jpg", data: await read(small) };
      }
    } catch {
      // Sent as it is.
    }
  }
  if (file.size > MAX_BYTES) throw new Error("That file is too big for the phone to send. The limit is 8 MB.");
  return { name: file.name, data: await read(file) };
}
