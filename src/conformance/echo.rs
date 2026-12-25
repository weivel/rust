//! The suite's own reading of the standard's `echo` test library: its definition's struct laid out by hand from
//! `test/echo/echo.h`, so a `library` vector calls through the very address the host registered, and the address
//! each definition's function answers, read through a load the suite makes of the same binary.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use super::shapes::DriverFailure;
use crate::core::LibraryBinary;
use crate::host::LibraryDeclaration;
use crate::standard::StandardContractsReader;

/// `echo_answer`, declared by hand from `echo.h`.
#[repr(C)]
struct EchoAnswer {
    size: u32,
    bytes: *const u8,
    length: usize,
}

/// `echo_definition`, declared by hand from `echo.h`: its `size`, then its context and three operations.
#[repr(C)]
struct EchoDefinition {
    size: u32,
    context: *mut c_void,
    echo: unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut EchoAnswer) -> i32,
    release: unsafe extern "C" fn(*mut c_void, *mut EchoAnswer),
    count_unloads: unsafe extern "C" fn(*mut c_void, *mut u64),
}

/// Reads the definition at `address` as an `echo_definition`, refusing one too small to carry every operation.
///
/// # Safety
/// `address` is what a function answering an `echo_definition` answered, from a binary still open.
unsafe fn definition_at<'a>(address: usize) -> Result<&'a EchoDefinition, DriverFailure> {
    // SAFETY: as the caller promised; the struct begins with its `size`, read before anything past it.
    let size = unsafe { std::ptr::read(address as *const u32) } as usize;
    if size < size_of::<EchoDefinition>() {
        return Err(format!(
            "the definition at {address:#x} is {size} bytes, too small for an echo_definition"
        ));
    }
    // SAFETY: the struct is at least an `echo_definition` long and lives while the binary is open.
    Ok(unsafe { &*(address as *const EchoDefinition) })
}

/// Echoes `text` through the definition at `address`, releasing its answer through the definition.
pub(crate) fn echo_through(address: usize, text: &str) -> Result<String, DriverFailure> {
    // SAFETY: the driver hands only the address a holder resolved, while its holding keeps the binary open.
    let definition = unsafe { definition_at(address)? };
    let mut answer = EchoAnswer {
        size: size_of::<EchoAnswer>() as u32,
        bytes: std::ptr::null(),
        length: 0,
    };
    // SAFETY: the input lives across the call and the answer is the driver's own.
    let status =
        unsafe { (definition.echo)(definition.context, text.as_ptr(), text.len(), &mut answer) };
    let answered = if answer.bytes.is_null() {
        Vec::new()
    } else {
        // SAFETY: the library answered `length` bytes, valid until their release below.
        unsafe { std::slice::from_raw_parts(answer.bytes, answer.length) }.to_vec()
    };
    // SAFETY: the answer the definition filled is released once, through the definition.
    unsafe { (definition.release)(definition.context, &mut answer) };
    if status != 0 {
        return Err(format!("the definition's echo answered status {status}"));
    }
    String::from_utf8(answered).map_err(|_| "the definition's echo answered no UTF-8".to_owned())
}

/// Hands the library a counter it adds one to when its binary is closed, which the caller keeps until the host that
/// loaded the binary is destroyed, the latest the binary closes.
pub(crate) fn count_unloads(address: usize, counter: &Arc<AtomicU64>) -> Result<(), DriverFailure> {
    // SAFETY: as for `echo_through`.
    let definition = unsafe { definition_at(address)? };
    // SAFETY: the counter is a `u64` its caller keeps past the binary's close, as `echo.h` asks.
    unsafe { (definition.count_unloads)(definition.context, counter.as_ptr()) };
    Ok(())
}

/// The address each contract's function answers, by the contract's id, read through a load of the binary the suite
/// makes and closes again while the host's load holds it, so the suite reads the very mapping the host loaded; none
/// for a library that carries no text.
pub(crate) fn answered_addresses(
    binary: &Path,
    declaration: &LibraryDeclaration,
    reader: &StandardContractsReader,
) -> Result<HashMap<String, usize>, DriverFailure> {
    let Some(described_by) = &declaration.described_by else {
        return Ok(HashMap::new());
    };
    let library = LibraryBinary::open(binary, Box::new(|| {}))
        .map_err(|answer| format!("the suite could not open {}: {answer}", binary.display()))?;
    let text = library
        .text(described_by)
        .map_err(|answer| answer.to_string())?;
    let contracts = reader
        .read_contracts(text.to_bytes())
        .map_err(|answer| answer.to_string())?;
    contracts
        .all()
        .into_iter()
        .filter_map(|contract| Some((contract.id, contract.answered_by?)))
        .map(|(id, symbol)| {
            let address = library
                .definition(&symbol)
                .map_err(|answer| answer.to_string())?;
            Ok((id, address))
        })
        .collect()
}
