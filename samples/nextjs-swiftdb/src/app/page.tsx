"use client";

import { FormEvent, useCallback, useEffect, useState } from "react";

interface User {
  id: string;
  document: {
    name: string;
    active: boolean;
  };
}

export default function Home() {
  const [users, setUsers] = useState<User[]>([]);
  const [id, setId] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    const response = await fetch("/api/users", { cache: "no-store" });
    if (!response.ok) {
      throw new Error("Could not load users from SwiftDB");
    }
    setUsers((await response.json()) as User[]);
  }, []);

  useEffect(() => {
    void refresh().catch(() => setError("Could not load users from SwiftDB"));
  }, [refresh]);

  async function createUser(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError("");

    try {
      const response = await fetch("/api/users", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          id: id.trim(),
          document: { name: name.trim(), active: true },
        }),
      });
      if (!response.ok) {
        const result = (await response.json()) as { error?: string };
        throw new Error(result.error ?? "Could not save the user");
      }
      setId("");
      setName("");
      await refresh();
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : "Could not save the user");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main>
      <p className="eyebrow">SwiftDB sample application</p>
      <h1>Next.js with an embedded document database</h1>
      <p className="intro">
        This App Router example sends browser requests to Node.js API routes.
        The routes call SwiftDB through its native C ABI; the database file and
        native library never enter the browser bundle.
      </p>

      <section className="panel" aria-labelledby="create-heading">
        <h2 id="create-heading">Save a user</h2>
        <form className="form" onSubmit={createUser}>
          <label>
            Document ID
            <input
              required
              value={id}
              onChange={(event) => setId(event.target.value)}
              placeholder="user-001"
            />
          </label>
          <label>
            Name
            <input
              required
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="Ada Lovelace"
            />
          </label>
          <button type="submit" disabled={busy}>
            {busy ? "Saving…" : "Save to SwiftDB"}
          </button>
        </form>

        <div className="section-heading">
          <h2>Stored documents</h2>
          <span className="count">{users.length} total</span>
        </div>
        {error ? <p className="error" role="alert">{error}</p> : null}
        {users.length > 0 ? (
          <ul className="users">
            {users.map((user) => (
              <li className="user" key={user.id}>
                <strong>{user.document.name}</strong>
                <span>
                  {user.id} · {user.document.active ? "active" : "inactive"}
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="hint">No documents yet. Add one using the form above.</p>
        )}
      </section>
    </main>
  );
}
