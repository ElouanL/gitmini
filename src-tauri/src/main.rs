// No Windows release console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Before all threads: GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, GIT_COMMON_DIR, GIT_OBJECT_DIRECTORY.
    gitmini_core::repo::sanitize_process_env();
    match gitmini_lib::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            gitmini_lib::logging::report_fatal(&error);
            ExitCode::FAILURE
        }
    }
}
