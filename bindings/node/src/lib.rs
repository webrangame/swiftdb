#![deny(clippy::all)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{c_char, CStr, CString};

use napi::{
  bindgen_prelude::{AsyncTask, Buffer, Env, Task},
  Error, Result, Status,
};
use napi_derive::napi;
use serde_json::Value;
use zeroize::Zeroizing;

struct OwnedResponse(*mut c_char);

impl Drop for OwnedResponse {
  fn drop(&mut self) {
    if !self.0.is_null() {
      // SAFETY: SwiftDB allocated this response and requires this matching deallocator.
      unsafe { swiftdb_ffi::swiftdb_string_free(self.0) };
    }
  }
}

fn read_response(pointer: *mut c_char) -> Result<String> {
  if pointer.is_null() {
    return Err(Error::new(
      Status::GenericFailure,
      "SwiftDB returned a null response",
    ));
  }

  let response = OwnedResponse(pointer);
  // SAFETY: SwiftDB returns a valid NUL-terminated UTF-8 string.
  let response = unsafe { CStr::from_ptr(response.0) };
  response
    .to_str()
    .map(str::to_owned)
    .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))
}

fn parse_result(response: &str) -> Result<Value> {
  let envelope: Value = serde_json::from_str(response)
    .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))?;

  if envelope.get("ok").and_then(Value::as_bool) != Some(true) {
    let message = envelope
      .get("error")
      .and_then(Value::as_str)
      .unwrap_or("SwiftDB returned an unspecified error");
    return Err(Error::new(Status::GenericFailure, message));
  }

  envelope
    .get("result")
    .cloned()
    .ok_or_else(|| Error::new(Status::GenericFailure, "SwiftDB response has no result"))
}

fn as_c_string(value: &str, label: &str) -> Result<CString> {
  CString::new(value)
    .map_err(|error| Error::new(Status::InvalidArg, format!("{label} contains NUL: {error}")))
}

pub struct OpenDatabase {
  path: String,
}

#[napi]
impl Task for OpenDatabase {
  type Output = u64;
  type JsValue = String;

  fn compute(&mut self) -> Result<Self::Output> {
    let path = as_c_string(&self.path, "database path")?;
    // SAFETY: The CString is NUL-terminated and remains alive for this call.
    let response = unsafe { swiftdb_ffi::swiftdb_open(path.as_ptr()) };
    let result = parse_result(&read_response(response)?)?;
    result
      .get("handle")
      .and_then(Value::as_u64)
      .ok_or_else(|| Error::new(Status::GenericFailure, "SwiftDB returned an invalid handle"))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.to_string())
  }
}

#[napi]
pub fn open_database(path: String) -> AsyncTask<OpenDatabase> {
  AsyncTask::new(OpenDatabase { path })
}

pub struct OpenEncryptedDatabase {
  path: String,
  key: Zeroizing<Vec<u8>>,
}

#[napi]
impl Task for OpenEncryptedDatabase {
  type Output = u64;
  type JsValue = String;

  fn compute(&mut self) -> Result<Self::Output> {
    let path = as_c_string(&self.path, "database path")?;
    // SAFETY: Both arguments remain alive for the duration of this call.
    let response = unsafe {
      swiftdb_ffi::swiftdb_open_encrypted(path.as_ptr(), self.key.as_ptr(), self.key.len())
    };
    let result = parse_result(&read_response(response)?)?;
    result
      .get("handle")
      .and_then(Value::as_u64)
      .ok_or_else(|| Error::new(Status::GenericFailure, "SwiftDB returned an invalid handle"))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.to_string())
  }
}

#[napi]
pub fn open_encrypted_database(path: String, key: Buffer) -> AsyncTask<OpenEncryptedDatabase> {
  AsyncTask::new(OpenEncryptedDatabase {
    path,
    key: Zeroizing::new(key.to_vec()),
  })
}

pub struct MigrateToEncryptedDatabase {
  source: String,
  destination: String,
  key: Zeroizing<Vec<u8>>,
}

#[napi]
impl Task for MigrateToEncryptedDatabase {
  type Output = bool;
  type JsValue = bool;

  fn compute(&mut self) -> Result<Self::Output> {
    let source = as_c_string(&self.source, "source path")?;
    let destination = as_c_string(&self.destination, "destination path")?;
    // SAFETY: The strings and key remain alive for the duration of this call.
    let response = unsafe {
      swiftdb_ffi::swiftdb_migrate_to_encrypted(
        source.as_ptr(),
        destination.as_ptr(),
        self.key.as_ptr(),
        self.key.len(),
      )
    };
    parse_result(&read_response(response)?)?;
    Ok(true)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

#[napi]
pub fn migrate_to_encrypted_database(
  source: String,
  destination: String,
  key: Buffer,
) -> AsyncTask<MigrateToEncryptedDatabase> {
  AsyncTask::new(MigrateToEncryptedDatabase {
    source,
    destination,
    key: Zeroizing::new(key.to_vec()),
  })
}

pub struct CallDatabase {
  handle: String,
  request: String,
}

#[napi]
impl Task for CallDatabase {
  type Output = String;
  type JsValue = String;

  fn compute(&mut self) -> Result<Self::Output> {
    let handle = parse_handle(&self.handle)?;
    let request = as_c_string(&self.request, "request JSON")?;
    // SAFETY: The request CString remains alive for this call; the handle came from SwiftDB.
    let response = unsafe { swiftdb_ffi::swiftdb_call(handle, request.as_ptr()) };
    let result = parse_result(&read_response(response)?)?;
    serde_json::to_string(&result)
      .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

#[napi]
pub fn call_database(handle: String, request: String) -> AsyncTask<CallDatabase> {
  AsyncTask::new(CallDatabase { handle, request })
}

pub struct CloseDatabase {
  handle: String,
}

#[napi]
impl Task for CloseDatabase {
  type Output = bool;
  type JsValue = bool;

  fn compute(&mut self) -> Result<Self::Output> {
    let handle = parse_handle(&self.handle)?;
    // SAFETY: The handle was returned by SwiftDB and is owned by this database instance.
    let response = unsafe { swiftdb_ffi::swiftdb_close(handle) };
    parse_result(&read_response(response)?)?;
    Ok(true)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

#[napi]
pub fn close_database(handle: String) -> AsyncTask<CloseDatabase> {
  AsyncTask::new(CloseDatabase { handle })
}

fn parse_handle(handle: &str) -> Result<u64> {
  handle.parse().map_err(|error| {
    Error::new(
      Status::InvalidArg,
      format!("invalid SwiftDB handle: {error}"),
    )
  })
}
