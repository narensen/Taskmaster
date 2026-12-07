# `@taskmaster/sdk`

Zero-dependency TypeScript client for controlling local and remote Taskmaster daemons over HTTPS and SSE.

```ts
import { TaskmasterClient } from "@taskmaster/sdk";

const tm = new TaskmasterClient({ baseUrl: "https://my-box.example.com" });
await tm.login("naren", process.env.TM_PASSWORD!);

const { id } = await tm.startRun({ prompt: "Add rate limiting", mode: "agent" });
for await (const ev of tm.streamRun(id)) {
  console.log(ev.event, ev.data);
}
```
