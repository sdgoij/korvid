import { appElement, react } from "./vendor/app.js";

export default async function main(app) {
  await react.openWindow(app, { title: "React app", width: 480, height: 320 }, appElement);
}
