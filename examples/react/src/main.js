import { react, titleElement } from "./vendor/react-app.js";

export default async function main(app) {
  await react.openWindow(app, { title: "React demo", width: 480, height: 320 }, titleElement);
}
