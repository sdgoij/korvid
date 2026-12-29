import type { App } from "korvid";
import { Counter } from "./counter";

export default async function main(app: App): Promise<void> {
  await app.openWindow({ title: "TypeScript Counter", width: 400, height: 300 }, Counter);
}
