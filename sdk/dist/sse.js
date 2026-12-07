/** Async-iterable Server-Sent Events parser over standard Fetch `ReadableStream`. */
export async function* parseSseStream(response, signal) {
    if (!response.body)
        return;
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buf = "";
    let eventName = "message";
    let eventId;
    let dataLines = [];
    const flush = () => {
        if (dataLines.length === 0)
            return null;
        const raw = dataLines.join("\n");
        let data = raw;
        try {
            data = JSON.parse(raw);
        }
        catch {
            // keep raw text
        }
        const out = { event: eventName, id: eventId, data };
        eventName = "message";
        eventId = undefined;
        dataLines = [];
        return out;
    };
    try {
        while (true) {
            if (signal?.aborted)
                break;
            const { value, done } = await reader.read();
            if (done)
                break;
            buf += decoder.decode(value, { stream: true });
            const lines = buf.split(/\r?\n/);
            buf = lines.pop() ?? "";
            for (const line of lines) {
                if (line === "") {
                    const ev = flush();
                    if (ev)
                        yield ev;
                    continue;
                }
                if (line.startsWith(":"))
                    continue;
                if (line.startsWith("event:")) {
                    eventName = line.slice(6).trim();
                }
                else if (line.startsWith("id:")) {
                    eventId = line.slice(3).trim();
                }
                else if (line.startsWith("data:")) {
                    dataLines.push(line.slice(5).trimStart());
                }
            }
        }
        const tail = flush();
        if (tail)
            yield tail;
    }
    finally {
        reader.releaseLock();
    }
}
