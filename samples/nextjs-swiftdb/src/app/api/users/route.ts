import { NextResponse } from "next/server";
import {
  listUsers,
  saveUser,
  type UserDocument,
} from "@/lib/swiftdb.server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

function isUserDocument(value: unknown): value is UserDocument {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const document = value as Record<string, unknown>;
  return (
    typeof document.name === "string" &&
    document.name.trim().length > 0 &&
    typeof document.active === "boolean"
  );
}

function internalError(error: unknown) {
  console.error("SwiftDB user operation failed", error);
  return NextResponse.json(
    { error: "The database operation failed" },
    { status: 500 },
  );
}

export function GET() {
  try {
    return NextResponse.json(listUsers());
  } catch (error) {
    return internalError(error);
  }
}

export async function POST(request: Request) {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json(
      { error: "Request body must be valid JSON" },
      { status: 400 },
    );
  }

  if (
    typeof body !== "object" ||
    body === null ||
    !("id" in body) ||
    typeof body.id !== "string" ||
    body.id.trim().length === 0 ||
    !("document" in body) ||
    !isUserDocument(body.document)
  ) {
    return NextResponse.json(
      { error: "Provide a non-empty id and a valid user document" },
      { status: 400 },
    );
  }

  try {
    const id = body.id.trim();
    saveUser(id, body.document);
    return NextResponse.json({ id, document: body.document });
  } catch (error) {
    return internalError(error);
  }
}
