import { NextResponse } from "next/server";
import {
  deleteUser,
  getUser,
  updateUser,
  type UserDocument,
} from "@/lib/swiftdb.server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

type RouteContext = { params: Promise<{ id: string }> };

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

export async function GET(_request: Request, { params }: RouteContext) {
  try {
    const { id } = await params;
    const document = getUser(id);
    return document
      ? NextResponse.json({ id, document })
      : NextResponse.json({ error: "User not found" }, { status: 404 });
  } catch (error) {
    return internalError(error);
  }
}

export async function PUT(request: Request, { params }: RouteContext) {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json(
      { error: "Request body must be valid JSON" },
      { status: 400 },
    );
  }
  if (!isUserDocument(body)) {
    return NextResponse.json(
      { error: "Provide a valid user document" },
      { status: 400 },
    );
  }

  try {
    const { id } = await params;
    if (!updateUser(id, body)) {
      return NextResponse.json({ error: "User not found" }, { status: 404 });
    }
    return NextResponse.json({ id, document: body });
  } catch (error) {
    return internalError(error);
  }
}

export async function DELETE(_request: Request, { params }: RouteContext) {
  try {
    const { id } = await params;
    return deleteUser(id)
      ? NextResponse.json({ deleted: true })
      : NextResponse.json({ error: "User not found" }, { status: 404 });
  } catch (error) {
    return internalError(error);
  }
}
