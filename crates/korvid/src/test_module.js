const api = globalThis.__korvid_test;
if (!api) {
  throw new Error("korvid: the test runtime is not installed");
}
export const test = api.test;
export const expect = api.expect;
export const render = api.render;
export const dispatch = api.dispatch;
