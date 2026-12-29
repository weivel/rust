//! The host program's command line, `weivel-host [--core <path>] [--standard <path>] [--end-within <milliseconds>]
//! <host library> [arguments...]`.

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::ending::{bound_the_end, end_now};
use super::options::{FAILED_RUN_EXIT, RunHostOptions};
use super::run::run_host;
use crate::context::{HostLog, LogRecord};

const USAGE: &str = "usage: weivel-host [--core <core library>] [--standard <standard library>] \
                     [--end-within <milliseconds>] <host library> [arguments...]";

/// How long the process of the command line may go on once its run was asked to end or began to, unless
/// `--end-within` says otherwise: longer than the 10 seconds a host library may give its plugins itself, so that one
/// that does ends first.
pub const END_WITHIN: Duration = Duration::from_secs(15);

/// The longest `--end-within`, which every platform's wait takes.
const LONGEST_BOUND_MILLIS: u32 = i32::MAX as u32;

/// Writes every record to standard error.
struct StandardErrorLog;

impl HostLog for StandardErrorLog {
    fn write(&self, record: &LogRecord) {
        match &record.plugin {
            Some(plugin) => eprintln!("weivel-host: {plugin}: {}", record.text),
            None => eprintln!("weivel-host: {}", record.text),
        }
    }
}

/// A shared library named as CMake names `name`, beside the running program.
fn beside_the_program(name: &str) -> PathBuf {
    let file = format!("{DLL_PREFIX}{name}{DLL_SUFFIX}");
    std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(|directory| directory.join(&file)))
        .unwrap_or_else(|| Path::new(&file).to_owned())
}

/// A whole number of milliseconds from 1 to [`LONGEST_BOUND_MILLIS`], or why the text is none.
fn bound_of(text: &OsString) -> Result<Duration, String> {
    text.to_str()
        .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|text| text.parse::<u32>().ok())
        .filter(|millis| (1..=LONGEST_BOUND_MILLIS).contains(millis))
        .map(|millis| Duration::from_millis(millis.into()))
        .ok_or_else(|| {
            format!(
                "weivel-host: --end-within takes a whole number of milliseconds from 1 to {LONGEST_BOUND_MILLIS}"
            )
        })
}

/// The command line read into a run's options and how long its process may take to end, or why it cannot be.
fn options_of(command_line: Vec<OsString>) -> Result<(RunHostOptions, Duration), String> {
    let mut end_within = END_WITHIN;
    let mut core = None;
    let mut standard = None;
    let mut words = command_line.into_iter();
    let host_library = loop {
        let word = words.next().ok_or_else(|| USAGE.to_owned())?;
        match word.to_str() {
            Some("--core") => {
                core = Some(PathBuf::from(words.next().ok_or_else(|| USAGE.to_owned())?))
            }
            Some("--standard") => {
                standard = Some(PathBuf::from(words.next().ok_or_else(|| USAGE.to_owned())?));
            }
            Some("--end-within") => {
                end_within = bound_of(&words.next().ok_or_else(|| USAGE.to_owned())?)?;
            }
            _ if word.as_encoded_bytes().starts_with(b"--end-within=") => {
                return Err(
                    "weivel-host: --end-within takes its milliseconds as an argument of its own"
                        .to_owned(),
                );
            }
            _ if word.as_encoded_bytes().starts_with(b"--") => return Err(USAGE.to_owned()),
            _ => break PathBuf::from(word),
        }
    };
    let arguments = words
        .map(|word| {
            word.into_string()
                .map_err(|word| format!("the argument {word:?} is not UTF-8, which start takes"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut options = RunHostOptions::new(
        host_library,
        core.unwrap_or_else(|| beside_the_program("weivel_core")),
        standard.unwrap_or_else(|| beside_the_program("weivel_standard")),
    );
    options.arguments = arguments;
    options.log = Some(Arc::new(StandardErrorLog));
    Ok((options, end_within))
}

/// The code a process exits with for a run's exit code: the code modulo 256, as a process's exit status holds one
/// byte on every platform the program runs on.
pub fn process_exit_code(exit: u32) -> u8 {
    (exit % 256) as u8
}

/// Runs the host program from its command line, without the program's own name, and ends the process with its code,
/// each terminate signal of the platform a stop request. The core and the standard are the shared libraries beside the
/// program unless `--core` and `--standard` name others.
///
/// The process ends within `--end-within` milliseconds of a stop request, or of the run's own end when none came,
/// [`END_WITHIN`] by default: what still holds it up then is named on standard error and the process ended, with the
/// run's code once `stop` answered it and [`FAILED_RUN_EXIT`] before. Once the run has ended, what its plugins left, a
/// thread, a drop, a library that unloads or a call into the host, has two seconds of that and is then named the same
/// way.
///
/// @implNote it ends the process where it stands instead of returning: an ordinary exit runs handlers of libraries
/// beside the threads plugins left, and on Windows ends the threads that could still end the process first.
pub fn main(command_line: Vec<OsString>) -> ! {
    let (options, end_within) = match options_of(command_line) {
        Ok(read) => read,
        Err(why) => {
            eprintln!("{why}");
            end_now(FAILED_RUN_EXIT);
        }
    };
    let Some(bounded) = bound_the_end(options.stop.clone(), end_within) else {
        eprintln!("weivel-host: the run could not be started: no thread could bound its end");
        end_now(FAILED_RUN_EXIT);
    };
    bounded.end_after_what_plugins_left(run_host(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn not_unicode(start: &str) -> OsString {
        use std::os::windows::ffi::OsStringExt;
        let words: Vec<u16> = start.encode_utf16().chain([0xd800]).collect();
        OsString::from_wide(&words)
    }

    #[cfg(unix)]
    fn not_unicode(start: &str) -> OsString {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec([start.as_bytes(), &[0xff]].concat())
    }

    fn refusal_of(word: OsString) -> Option<String> {
        options_of(vec![word, "host".into()]).err()
    }

    #[test]
    fn an_option_that_is_no_unicode_is_taken_for_no_host_library() {
        assert_eq!(refusal_of(not_unicode("--unknown")).as_deref(), Some(USAGE));
        assert!(
            refusal_of(not_unicode("--end-within="))
                .is_some_and(|why| why.contains("an argument of its own"))
        );
    }

    #[test]
    fn a_host_library_whose_path_is_no_unicode_is_taken() {
        assert_eq!(refusal_of(not_unicode("host")), None);
    }
}
