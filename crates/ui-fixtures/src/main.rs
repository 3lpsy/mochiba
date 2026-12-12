//! CLI emitting `uishot` JSON fixtures for `mochiba`.

use std::env;
use std::process::ExitCode;

use mochiba_ui_fixtures::{bundle, scenario, scenario_names};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => print_result(bundle()),
        [flag] if flag == "--all" => print_result(bundle()),
        [flag] if flag == "--list" => {
            for name in scenario_names() {
                println!("{name}");
            }
            ExitCode::SUCCESS
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("usage: mochiba-ui-fixtures [--all | --list | --scenario <name>]");
            ExitCode::SUCCESS
        }
        [flag, name] if flag == "--scenario" => match scenario(name) {
            Ok(Some(entry)) => print_json(&entry),
            Ok(None) => {
                eprintln!(
                    "unknown scenario '{name}'; available: {}",
                    scenario_names().join(", ")
                );
                ExitCode::FAILURE
            }
            Err(error) => {
                eprintln!("failed to build scenario '{name}': {error}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("usage: mochiba-ui-fixtures [--all | --list | --scenario <name>]");
            ExitCode::FAILURE
        }
    }
}

fn print_result<T: serde::Serialize>(result: Result<T, serde_json::Error>) -> ExitCode {
    match result {
        Ok(value) => print_json(&value),
        Err(error) => {
            eprintln!("failed to build fixtures: {error}");
            ExitCode::FAILURE
        }
    }
}

fn print_json<T: serde::Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("failed to serialize fixtures: {error}");
            ExitCode::FAILURE
        }
    }
}
