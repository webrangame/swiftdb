import "server-only";

import { mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import koffi from "koffi";

export interface UserDocument {
  name: string;
  active: boolean;
}

export interface StoredUser {
  id: string;
  document: UserDocument;
}

interface Envelope<T> {
  ok: boolean;
  result?: T;
  error?: string;
}

interface NativeState {
  handle: number;
  call: (request: Record<string, unknown>) => unknown;
  close: () => void;
}

declare global {
  var __swiftDbNativeState: NativeState | undefined;
}

function parseResponse<T>(response: string): T {
  const envelope = JSON.parse(response) as Envelope<T>;
  if (!envelope.ok) {
    throw new Error(envelope.error ?? "SwiftDB returned an unspecified error");
  }
  return envelope.result as T;
}

function getNativeState(): NativeState {
  if (globalThis.__swiftDbNativeState) {
    return globalThis.__swiftDbNativeState;
  }

  const configuredLibraryPath = process.env.SWIFTDB_LIBRARY_PATH;
  if (!configuredLibraryPath) {
    throw new Error("Set SWIFTDB_LIBRARY_PATH to the SwiftDB native library");
  }

  const library = koffi.load(
    resolve(/*turbopackIgnore: true*/ process.cwd(), configuredLibraryPath),
  );
  const freeResponse = library.func("swiftdb_string_free", "void", ["char *"]);
  const OwnedResponse = koffi.disposable(
    "SwiftDbOwnedResponse",
    "str",
    freeResponse,
  );
  const open = library.func("swiftdb_open", OwnedResponse, ["str"]);
  const call = library.func("swiftdb_call", OwnedResponse, [
    "uint64_t",
    "str",
  ]);
  const close = library.func("swiftdb_close", OwnedResponse, ["uint64_t"]);

  const databasePath = resolve(
    /*turbopackIgnore: true*/ process.cwd(),
    process.env.SWIFTDB_PATH ?? "./data/nextjs.swdb",
  );
  mkdirSync(dirname(databasePath), { recursive: true });

  const opened = parseResponse<{ handle: number }>(open(databasePath));
  if (!Number.isSafeInteger(opened.handle) || opened.handle <= 0) {
    throw new Error("SwiftDB returned an invalid database handle");
  }

  const state: NativeState = {
    handle: opened.handle,
    call: (request) =>
      parseResponse(
        call(opened.handle, JSON.stringify(request)),
      ),
    close: () => {
      parseResponse(close(opened.handle));
    },
  };
  globalThis.__swiftDbNativeState = state;
  process.once("exit", () => {
    try {
      state.close();
    } catch (error) {
      console.error("Could not close the SwiftDB handle cleanly", error);
    }
  });
  return state;
}

function request<T>(body: Record<string, unknown>): T {
  return getNativeState().call(body) as T;
}

export function listUsers(): StoredUser[] {
  return request<StoredUser[]>({ op: "list", collection: "users" });
}

export function saveUser(id: string, document: UserDocument): void {
  request({ op: "replace", collection: "users", id, document });
}

export function getUser(id: string): UserDocument | null {
  const result = request<{ found: boolean; document?: UserDocument }>({
    op: "get",
    collection: "users",
    id,
  });
  return result.found ? result.document ?? null : null;
}

export function updateUser(id: string, document: UserDocument): boolean {
  const result = request<{ updated: boolean }>({
    op: "update",
    collection: "users",
    id,
    document,
  });
  return result.updated;
}

export function deleteUser(id: string): boolean {
  const result = request<{ deleted: boolean }>({
    op: "delete",
    collection: "users",
    id,
  });
  return result.deleted;
}
