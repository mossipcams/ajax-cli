use crate::CliError;

pub(crate) fn run(matches: &clap::ArgMatches) -> Result<i32, CliError> {
    let status = std::process::Command::new("python3")
        .arg("-c")
        .arg(ajax_core::adapters::docker_sandbox::DELEGATE_CLIENT)
        .arg("delegate")
        .args(client_args(matches))
        .status();
    match status {
        Ok(status) => Ok(status.code().unwrap_or(1)),
        Err(_) => Err(CliError::CommandFailed(
            "python3 is required for ajax delegate".to_string(),
        )),
    }
}

fn client_args(matches: &clap::ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>("args")
        .map(|values| values.cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::client_args;

    #[test]
    fn delegate_subcommand_collects_trailing_args() {
        let matches = crate::cli::build_cli()
            .try_get_matches_from(["ajax", "delegate", "spawn", "--harness", "pi", "--wait"])
            .expect("delegate subcommand should parse");
        let (_, delegate) = matches.subcommand().expect("delegate subcommand");
        assert_eq!(
            client_args(delegate),
            vec!["spawn", "--harness", "pi", "--wait"]
        );
    }
}
