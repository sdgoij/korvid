import { div } from "korvid";
import { expect, render, test } from "korvid/test";
import { host_pid } from "host_info";

function Status() {
  return div()
    .id("status")
    .child("platform=" + host_platform())
    .child("pid=" + host_pid());
}

test("host globals and modules are available in tests", () => {
  const view = render(Status);
  const status = view.find("status");
  if (status === null) {
    throw new Error("the Status component has no status element");
  }
  expect(status.text).toContain("platform=" + host_platform());
  expect(status.text).toContain("pid=" + host_pid());
});
