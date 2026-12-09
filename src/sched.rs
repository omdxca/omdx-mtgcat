// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! CPU priority for the recognition work, so the preview keeps streaming while it runs.
//!
//! The picture search (rayon, on every core) and tesseract (a child process) can keep all the
//! cores busy for half a second at a time. The capture, encoder and HTTP threads of the preview
//! then wait for a core, and the stream stalls and catches up in a burst. Lowering the priority of
//! the thread that does the recognition (the main thread; the rayon workers and tesseract start
//! from it and inherit it) lets those mostly idle threads run first. An unprivileged process can
//! lower its priority, never raise it, so the preview threads must be started before this is called.

/// How much nicer than the preview threads the recognition runs.
pub const RECOGNITION_NICE: i32 = 8;

/// Lowers the priority of the calling thread (Linux: only this thread, and threads and processes it
/// starts afterwards). Returns false when it did not work; nothing else depends on it.
pub fn lower_current_thread(nice: i32) -> bool {
    // SAFETY: setpriority has no memory effects; who = 0 means the calling thread on Linux.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_can_lower_its_own_priority() {
        let h = std::thread::spawn(|| {
            let before = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
            assert!(lower_current_thread(before + 3));
            unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) - before }
        });
        assert_eq!(h.join().unwrap(), 3);
    }
}
