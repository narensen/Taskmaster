import type { StreamEvent } from "./types.js";
/** Async-iterable Server-Sent Events parser over standard Fetch `ReadableStream`. */
export declare function parseSseStream(response: Response, signal?: AbortSignal): AsyncGenerator<StreamEvent>;
