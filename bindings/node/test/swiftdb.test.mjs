import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Database } from "../dist/index.js";

test("async CRUD persists documents across reopen", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "swiftdb-node-"));
  t.after(() => rm(directory, { recursive: true, force: true }));

  const db = await Database.open(join(directory, "data", "app.swdb"));
  const users = db.collection("users");

  await users.insert("user-1", { name: "Ada", active: true });
  await assert.rejects(
    users.insert("user-1", { name: "Duplicate", active: true }),
    /already exists/,
  );
  assert.deepEqual(await users.get("user-1"), { name: "Ada", active: true });
  assert.equal(await users.update("user-1", { name: "Ada Lovelace", active: false }), true);
  assert.deepEqual(await users.find("active", false), [
    { id: "user-1", document: { name: "Ada Lovelace", active: false } },
  ]);
  assert.deepEqual(await users.list(), [
    { id: "user-1", document: { name: "Ada Lovelace", active: false } },
  ]);
  assert.equal(await users.delete("user-1"), true);
  assert.equal(await users.delete("user-1"), false);
  await db.close();
  await db.close();

  const reopened = await Database.open(join(directory, "data", "app.swdb"));
  assert.deepEqual(await reopened.collection("users").list(), []);
  await reopened.close();
});
