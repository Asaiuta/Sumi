//! Arguments are parsed before instance admission so invalid measurement flags
//! cannot wake another process. No-activate is available only with a probe owner.
//! It controls new-window startup, not existing-instance wakeup. Collectors must
//! supply a fresh, isolated SUMI_DATA_DIR; never reuse a running profile.
use anyhow::{Context, Result, bail, ensure};
use std::{ffi::OsString, path::PathBuf};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Arguments {
    pub directory: Option<PathBuf>,
    pub no_activate: bool,
}

pub fn arguments() -> Result<Arguments> {
    parse(std::env::args_os().skip(1))
}

pub fn no_activate_requested() -> bool {
    std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--probe-no-activate")
}

fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Arguments> {
    let mut arguments = arguments.into_iter();
    let mut parsed = Arguments::default();
    while let Some(flag) = arguments.next() {
        if flag == "--native-probe" {
            ensure!(parsed.directory.is_none(), "Duplicate --native-probe");
            let directory = arguments
                .next()
                .context("--native-probe requires a fresh directory")?;
            ensure!(
                !directory.is_empty() && !directory.to_string_lossy().starts_with("--"),
                "--native-probe requires a directory, not another option"
            );
            parsed.directory = Some(PathBuf::from(directory));
        } else if flag == "--probe-no-activate" {
            ensure!(!parsed.no_activate, "Duplicate --probe-no-activate");
            parsed.no_activate = true;
        } else {
            bail!("Unknown native measurement argument: {flag:?}");
        }
    }
    ensure!(
        !parsed.no_activate || parsed.directory.is_some(),
        "--probe-no-activate requires --native-probe <fresh-directory>"
    );
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Result<Arguments> {
        parse(values.iter().map(OsString::from))
    }

    #[test]
    fn existing_launch_modes_keep_activation() {
        assert_eq!(args(&[]).unwrap(), Arguments::default());
        assert_eq!(
            args(&["--native-probe", "capture"]).unwrap(),
            Arguments {
                directory: Some("capture".into()),
                no_activate: false,
            }
        );
    }

    #[test]
    fn explicit_probe_can_disable_activation_in_either_order() {
        for values in [
            ["--native-probe", "capture", "--probe-no-activate"],
            ["--probe-no-activate", "--native-probe", "capture"],
        ] {
            assert_eq!(
                args(&values).unwrap(),
                Arguments {
                    directory: Some("capture".into()),
                    no_activate: true,
                }
            );
        }
    }

    #[test]
    fn invalid_or_unowned_modes_are_rejected() {
        for values in [
            vec!["--probe-no-activate"],
            vec!["--native-probe"],
            vec!["--native-probe", ""],
            vec!["--native-probe", "--probe-no-activate"],
            vec!["--native-probe", "one", "--native-probe", "two"],
            vec![
                "--native-probe",
                "one",
                "--probe-no-activate",
                "--probe-no-activate",
            ],
            vec!["--native-probe", "one", "unexpected"],
        ] {
            assert!(args(&values).is_err(), "accepted {values:?}");
        }
    }
}
