import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Database, ENCRYPTION_KEY_SIZE } from "../dist/index.js";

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

test("encrypted databases authenticate their key and hide document contents", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "swiftdb-node-encrypted-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "private.swdb");
  const key = randomBytes(ENCRYPTION_KEY_SIZE);
  const originalKey = Buffer.from(key);
  const secret = "private-value";

  const db = await Database.openEncrypted(path, key);
  assert.deepEqual(key, originalKey);
  await db.collection("secrets").insert("secret-1", { value: secret });
  await db.close();

  const bytes = await readFile(path);
  assert.equal(bytes.includes(Buffer.from(secret)), false);
  await assert.rejects(Database.open(path), /encrypted/i);
  await assert.rejects(
    Database.openEncrypted(path, randomBytes(ENCRYPTION_KEY_SIZE)),
    /authentication failed/i,
  );

  const reopened = await Database.openEncrypted(path, key);
  assert.deepEqual(await reopened.collection("secrets").get("secret-1"), {
    value: secret,
  });
  await reopened.close();
  assert.deepEqual(key, originalKey);
  key.fill(0);
});

test("plaintext migration preserves the source and refuses an existing destination", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "swiftdb-node-migration-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const source = join(directory, "source.swdb");
  const destination = join(directory, "encrypted.swdb");
  const secret = "private-migration-value";
  const key = randomBytes(ENCRYPTION_KEY_SIZE);
  const originalKey = Buffer.from(key);

  const plaintext = await Database.open(source);
  await plaintext.collection("secrets").insert("secret-1", { value: secret });
  await plaintext.close();
  const original = await readFile(source);

  await Database.migrateToEncrypted(source, destination, key);

  assert.deepEqual(key, originalKey);
  assert.deepEqual(await readFile(source), original);
  assert.equal((await readFile(destination)).includes(Buffer.from(secret)), false);
  const encrypted = await Database.openEncrypted(destination, key);
  assert.deepEqual(await encrypted.collection("secrets").get("secret-1"), {
    value: secret,
  });
  await encrypted.close();
  await assert.rejects(
    Database.migrateToEncrypted(source, destination, key),
    /exists/i,
  );
  key.fill(0);
});

test("encrypted APIs reject keys that are not 32 bytes", async () => {
  await assert.rejects(
    Database.openEncrypted("unused.swdb", new Uint8Array(31)),
    /exactly 32 bytes/i,
  );
});
