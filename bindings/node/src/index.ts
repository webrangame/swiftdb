import { mkdir } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import {
  callDatabase,
  closeDatabase,
  openDatabase,
} from "../index.js";

export interface StoredDocument<T> {
  id: string;
  document: T;
}

type Executor = <T>(command: Record<string, unknown>) => Promise<T>;

export class Database {
  readonly #handle: string;
  #pending: Promise<void> = Promise.resolve();
  #closed = false;
  #closing: Promise<void> | undefined;

  private constructor(handle: string) {
    this.#handle = handle;
  }

  static async open(path: string): Promise<Database> {
    const databasePath = resolve(path);
    await mkdir(dirname(databasePath), { recursive: true });
    const handle = await openDatabase(databasePath);
    return new Database(handle);
  }

  collection<T = unknown>(name: string): Collection<T> {
    if (this.#closed) {
      throw new Error("SwiftDB database is closed");
    }
    if (name.trim().length === 0) {
      throw new TypeError("Collection name must not be empty");
    }
    const execute: Executor = <Value>(command: Record<string, unknown>) =>
      this.#request<Value>({ ...command, collection: name });
    return new Collection<T>(execute);
  }

  close(): Promise<void> {
    if (!this.#closing) {
      this.#closed = true;
      this.#closing = this.#pending.then(async () => {
        await closeDatabase(this.#handle);
      });
    }
    return this.#closing;
  }

  #request<T>(command: Record<string, unknown>): Promise<T> {
    if (this.#closed) {
      return Promise.reject(new Error("SwiftDB database is closed"));
    }

    let requestJson: string;
    try {
      const serialized = JSON.stringify(command);
      if (serialized === undefined) {
        throw new TypeError("SwiftDB request is not JSON serializable");
      }
      requestJson = serialized;
    } catch (error) {
      return Promise.reject(error);
    }

    const operation = this.#pending.then(async () => {
      const response = await callDatabase(this.#handle, requestJson);
      return JSON.parse(response) as T;
    });
    this.#pending = operation.then(
      () => undefined,
      () => undefined,
    );
    return operation;
  }
}

export class Collection<T = unknown> {
  constructor(private readonly execute: Executor) {}

  async insert(id: string, document: T): Promise<void> {
    await this.execute({ op: "insert", id, document });
  }

  async replace(id: string, document: T): Promise<void> {
    await this.execute({ op: "replace", id, document });
  }

  async update(id: string, document: T): Promise<boolean> {
    const result = await this.execute<{ updated: boolean }>({
      op: "update",
      id,
      document,
    });
    return result.updated;
  }

  async get(id: string): Promise<T | null> {
    const result = await this.execute<{ found: boolean; document: T | null }>({
      op: "get",
      id,
    });
    return result.found ? result.document : null;
  }

  async delete(id: string): Promise<boolean> {
    const result = await this.execute<{ deleted: boolean }>({
      op: "delete",
      id,
    });
    return result.deleted;
  }

  list(): Promise<StoredDocument<T>[]> {
    return this.execute<StoredDocument<T>[]>({ op: "list" });
  }

  find(field: string, value: unknown): Promise<StoredDocument<T>[]> {
    return this.execute<StoredDocument<T>[]>({ op: "find", field, value });
  }
}
