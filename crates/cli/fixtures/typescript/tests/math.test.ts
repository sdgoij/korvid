import { expect, test } from "korvid/test";
import { answer, doubled } from "../src/util";

test("erases types and resolves TypeScript imports", () => {
    const value: number = doubled(answer());
    expect(value).toBe(84);
});
