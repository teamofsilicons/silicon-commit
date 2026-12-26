import assert from "node:assert/strict";
import { test } from "node:test";
import { ApiError } from "../lib/errors";
import { together } from "../lib/client/together";

function service() {
  const calls: string[][] = [];
  const name = together<string>(async (ids) => {
    calls.push(ids);
    if (ids.includes("c:down")) throw new ApiError({ status: 503, code: "provider_unavailable", message: "Down." });
    const known = ids.filter((id) => id !== "c:nobody");
    return { people: Object.fromEntries(known.map((id) => [id, id.toUpperCase()])), not_found: ids.filter((id) => id === "c:nobody") };
  });
  return { calls, name };
}

test("everything wanted at the same moment goes into one call", async () => {
  const { calls, name } = service();
  assert.deepEqual(await Promise.all([name("c:ada"), name("c:bea"), name("c:ada")]), ["C:ADA", "C:BEA", "C:ADA"]);
  assert.deepEqual(calls, [["c:ada", "c:bea"]]);
  assert.equal(await name("c:cleo"), "C:CLEO");
  assert.equal(calls.length, 2);
});

test("an unknown id fails alone", async () => {
  const { name } = service();
  const [ada, nobody] = await Promise.allSettled([name("c:ada"), name("c:nobody")]);
  assert.equal(ada.status, "fulfilled");
  assert.ok(nobody.status === "rejected" && ApiError.is(nobody.reason, "not_found"));
});

test("one call names at most 100 ids", async () => {
  const { calls, name } = service();
  await Promise.all(Array.from({ length: 150 }, (_, number) => name(`c:${number}`)));
  assert.deepEqual(calls.map((ids) => ids.length), [100, 50]);
});

test("a failed call fails everybody who waited, and the next one asks again", async () => {
  const { calls, name } = service();
  const waiting = await Promise.allSettled([name("c:ada"), name("c:down")]);
  assert.ok(waiting.every((result) => result.status === "rejected"));
  assert.equal(await name("c:ada"), "C:ADA");
  assert.equal(calls.length, 2);
});
