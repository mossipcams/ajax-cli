use std::path::Path;

use crate::adapters::docker_sandbox::{stable_hash, DELEGATE_CLIENT};

pub const DOCKERFILE: &str = include_str!("../sbx.Dockerfile");

pub const REPOSITORY: &str = "ajax-sbx";
pub const DOCKER_REPOSITORY: &str = "ajax-sbx-docker";
const ASSEMBLED: &str = "sandbox-kit-assembled";
const SEVEN_DAYS_SECS: u64 = 7 * 24 * 60 * 60;
const DOCKER_IO_LIBRARY_PREFIX: &str = "docker.io/library/";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Template {
    pub repository: String,
    pub tag: String,
    pub image_id: String,
}

impl Template {
    pub fn reference(&self) -> String {
        format!("{}:{}", self.repository, self.tag)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaleTemplate {
    pub reference: String,
    pub assembled: Vec<String>,
}

pub fn repository_for(main_checkout: &Path) -> &'static str {
    if main_checkout.join(".devcontainer").is_dir() {
        DOCKER_REPOSITORY
    } else {
        REPOSITORY
    }
}

pub fn template_reference(repository: &str, harnesses: &str, built_at_secs: u64) -> String {
    format!(
        "{repository}:{}-{:016x}-{built_at_secs}",
        build_hash(),
        stable_hash(harnesses.as_bytes())
    )
}

pub fn parse_templates(listing: &str) -> Vec<Template> {
    let mut templates = Vec::new();
    for line in listing.lines() {
        let mut fields = line.split_whitespace();
        let Some(repository) = fields.next() else {
            continue;
        };
        if repository == "REPOSITORY" {
            continue;
        }
        let Some(tag) = fields.next() else {
            continue;
        };
        let Some(image_id) = fields.next() else {
            continue;
        };
        templates.push(Template {
            repository: repository
                .strip_prefix(DOCKER_IO_LIBRARY_PREFIX)
                .unwrap_or(repository)
                .to_string(),
            tag: tag.to_string(),
            image_id: image_id.to_string(),
        });
    }
    templates
}

pub fn current_template<'a>(repository: &str, templates: &'a [Template]) -> Option<&'a Template> {
    current_template_index(repository, templates).map(|index| &templates[index])
}

pub fn is_up_to_date(repository: &str, templates: &[Template], harnesses: &str) -> bool {
    let Some(current) = current_template(repository, templates) else {
        return false;
    };
    let Some((_, harness_hash, _)) = parse_tag(&current.tag) else {
        return false;
    };
    harness_hash == format!("{:016x}", stable_hash(harnesses.as_bytes()))
}

pub fn stale_templates(
    repository: &str,
    templates: &[Template],
    now_secs: u64,
) -> Vec<StaleTemplate> {
    let current_index = current_template_index(repository, templates);
    let build_d = build_hash();
    let mut stale_flags = vec![false; templates.len()];
    for (index, template) in templates.iter().enumerate() {
        if Some(index) == current_index || template.repository != repository {
            continue;
        }
        let Some((d, _, built_at)) = parse_tag(&template.tag) else {
            continue;
        };
        let stale = if d == build_d {
            true
        } else {
            now_secs.saturating_sub(built_at) > SEVEN_DAYS_SECS
        };
        stale_flags[index] = stale;
    }
    let mut stale = Vec::new();
    for (index, template) in templates.iter().enumerate() {
        if !stale_flags[index] {
            continue;
        }
        let protected = templates.iter().enumerate().any(|(other_index, other)| {
            other.repository == repository
                && !stale_flags[other_index]
                && other.image_id == template.image_id
        });
        let assembled = if protected {
            Vec::new()
        } else {
            templates
                .iter()
                .filter(|other| {
                    other.repository == ASSEMBLED && other.image_id == template.image_id
                })
                .map(Template::reference)
                .collect()
        };
        stale.push(StaleTemplate {
            reference: template.reference(),
            assembled,
        });
    }
    stale
}

pub fn list_argv() -> Vec<String> {
    vec![
        "--no-input".to_string(),
        "template".to_string(),
        "ls".to_string(),
    ]
}

pub fn load_argv(tar: &Path) -> Vec<String> {
    vec![
        "--no-input".to_string(),
        "template".to_string(),
        "load".to_string(),
        tar.display().to_string(),
    ]
}

pub fn rm_argv(reference: &str) -> Vec<String> {
    vec![
        "--no-input".to_string(),
        "template".to_string(),
        "rm".to_string(),
        "--force".to_string(),
        reference.to_string(),
    ]
}

fn build_hash() -> String {
    let mut bytes = DOCKERFILE.as_bytes().to_vec();
    bytes.extend_from_slice(DELEGATE_CLIENT.as_bytes());
    format!("{:016x}", stable_hash(&bytes))
}

fn current_template_index(repository: &str, templates: &[Template]) -> Option<usize> {
    let build_d = build_hash();
    templates
        .iter()
        .enumerate()
        .filter(|(_, template)| template.repository == repository)
        .filter_map(|(index, template)| {
            let (d, _, built_at) = parse_tag(&template.tag)?;
            (d == build_d).then_some((index, built_at))
        })
        .max_by_key(|(_, built_at)| *built_at)
        .map(|(index, _)| index)
}

fn parse_tag(tag: &str) -> Option<(&str, &str, u64)> {
    let mut parts = tag.split('-');
    let d = parts.next()?;
    let h = parts.next()?;
    let s = parts.next()?;
    if parts.next().is_some() || !is_hex16(d) || !is_hex16(h) || !is_decimal(s) {
        return None;
    }
    Some((d, h, s.parse().ok()?))
}

fn is_hex16(part: &str) -> bool {
    part.len() == 16
        && part
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_decimal(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::docker_sandbox::DOCKERFILE as AGENT_DOCKERFILE;
    use std::fs;

    fn template(repository: &str, tag: &str, image_id: &str) -> Template {
        Template {
            repository: repository.to_string(),
            tag: tag.to_string(),
            image_id: image_id.to_string(),
        }
    }

    fn tag_for(d: &str, h: &str, built_at: u64) -> String {
        format!("{d}-{h}-{built_at}")
    }

    fn harness_hash(harnesses: &str) -> String {
        format!("{:016x}", stable_hash(harnesses.as_bytes()))
    }

    #[test]
    fn parse_templates_parses_real_table() {
        let listing = "REPOSITORY                                TAG                IMAGE ID       FLAVOR   CREATED\ndocker.io/library/ajax-sbx                probe              d266c67c9ba0   shell    2m\ndocker.io/library/sandbox-kit-assembled   52d8ab7d31f1c28c   0ec0b457d9ce   shell    5d";
        assert_eq!(
            parse_templates(listing),
            vec![
                template("ajax-sbx", "probe", "d266c67c9ba0"),
                template("sandbox-kit-assembled", "52d8ab7d31f1c28c", "0ec0b457d9ce"),
            ]
        );
    }

    #[test]
    fn template_reference_has_three_parts_and_depends_on_harnesses() {
        let reference = template_reference(REPOSITORY, "harness-one", 42);
        let (_, tag) = reference.rsplit_once(':').unwrap_or(("", ""));
        let parts: Vec<&str> = tag.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].len(), 16);
        assert_eq!(parts[1].len(), 16);
        assert_eq!(parts[2], "42");
        assert_ne!(reference, template_reference(REPOSITORY, "harness-two", 42));
    }

    #[test]
    fn repository_for_selects_repository_from_devcontainer_folder() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/sbx-template-tests/repository-for");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(repository_for(&dir), REPOSITORY);
        fs::create_dir_all(dir.join(".devcontainer")).unwrap();
        assert_eq!(repository_for(&dir), DOCKER_REPOSITORY);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn current_template_picks_largest_secs_numerically() {
        let d = build_hash();
        let h = harness_hash("harnesses");
        let templates = vec![
            template(REPOSITORY, &tag_for(&d, &h, 9), "id9"),
            template(REPOSITORY, &tag_for(&d, &h, 10), "id10"),
            template(REPOSITORY, &tag_for("ffffffffffffffff", &h, 999), "other-d"),
            template(REPOSITORY, "probe", "malformed"),
        ];
        assert_eq!(
            current_template(REPOSITORY, &templates).map(Template::reference),
            Some(format!("{REPOSITORY}:{}", tag_for(&d, &h, 10)))
        );
    }

    #[test]
    fn repositories_do_not_share_current_up_to_date_or_stale() {
        let now = 2_000_000_u64;
        let d = build_hash();
        let plain_h = harness_hash("plain");
        let docker_h = harness_hash("docker");
        let plain_current = template(REPOSITORY, &tag_for(&d, &plain_h, now), "plain-current");
        let docker_current = template(
            DOCKER_REPOSITORY,
            &tag_for(&d, &docker_h, now),
            "docker-current",
        );
        let plain_stale = template(REPOSITORY, &tag_for(&d, &plain_h, now - 50), "plain-old");
        let docker_stale = template(
            DOCKER_REPOSITORY,
            &tag_for(&d, &docker_h, now - 50),
            "docker-old",
        );
        let templates = vec![plain_current, docker_current, plain_stale, docker_stale];

        assert_eq!(
            current_template(REPOSITORY, &templates).map(Template::reference),
            Some(format!("{REPOSITORY}:{}", tag_for(&d, &plain_h, now)))
        );
        assert_eq!(
            current_template(DOCKER_REPOSITORY, &templates).map(Template::reference),
            Some(format!(
                "{DOCKER_REPOSITORY}:{}",
                tag_for(&d, &docker_h, now)
            ))
        );
        assert!(is_up_to_date(REPOSITORY, &templates, "plain"));
        assert!(!is_up_to_date(REPOSITORY, &templates, "docker"));
        assert!(is_up_to_date(DOCKER_REPOSITORY, &templates, "docker"));
        assert!(!is_up_to_date(DOCKER_REPOSITORY, &templates, "plain"));

        let plain_stale_only = stale_templates(REPOSITORY, &templates, now);
        assert_eq!(plain_stale_only.len(), 1);
        assert!(plain_stale_only[0]
            .reference
            .starts_with(&format!("{REPOSITORY}:")));
        let docker_stale_only = stale_templates(DOCKER_REPOSITORY, &templates, now);
        assert_eq!(docker_stale_only.len(), 1);
        assert!(docker_stale_only[0]
            .reference
            .starts_with(&format!("{DOCKER_REPOSITORY}:")));
    }

    #[test]
    fn is_up_to_date_tracks_harnesses() {
        let d = build_hash();
        let current = template(
            REPOSITORY,
            &tag_for(&d, &harness_hash("harnesses"), 7),
            "id",
        );
        assert!(is_up_to_date(
            REPOSITORY,
            std::slice::from_ref(&current),
            "harnesses"
        ));
        assert!(!is_up_to_date(REPOSITORY, &[current], "other-harnesses"));
        assert!(!is_up_to_date(REPOSITORY, &[], "harnesses"));
    }

    #[test]
    fn stale_templates_classifies_and_attaches_assembled() {
        let now = 1_000_000_u64;
        let d = build_hash();
        let current = template(
            REPOSITORY,
            &tag_for(&d, &harness_hash("current"), now),
            "current-id",
        );
        let superseded = template(
            REPOSITORY,
            &tag_for(&d, &harness_hash("old"), now - 100),
            "superseded-id",
        );
        let recent_other_d = template(
            REPOSITORY,
            &tag_for(
                "aaaaaaaaaaaaaaaa",
                &harness_hash("recent"),
                now - 6 * 24 * 60 * 60,
            ),
            "recent-id",
        );
        let old_other_d = template(
            REPOSITORY,
            &tag_for(
                "bbbbbbbbbbbbbbbb",
                &harness_hash("old-other"),
                now - 8 * 24 * 60 * 60,
            ),
            "old-other-id",
        );
        let shared_with_current = template(
            REPOSITORY,
            &tag_for(&d, &harness_hash("shared"), now - 200),
            "current-id",
        );
        let templates = vec![
            current,
            superseded,
            recent_other_d,
            old_other_d,
            shared_with_current,
            template(ASSEMBLED, "assembled-superseded", "superseded-id"),
            template(ASSEMBLED, "assembled-shared", "current-id"),
            template(ASSEMBLED, "assembled-unrelated", "unrelated-id"),
            template(REPOSITORY, "probe", "probe-id"),
            template("other", "tag", "other-id"),
        ];
        assert_eq!(
            stale_templates(REPOSITORY, &templates, now),
            vec![
                StaleTemplate {
                    reference: format!(
                        "{REPOSITORY}:{}",
                        tag_for(&d, &harness_hash("old"), now - 100)
                    ),
                    assembled: vec!["sandbox-kit-assembled:assembled-superseded".to_string()],
                },
                StaleTemplate {
                    reference: format!(
                        "{REPOSITORY}:{}",
                        tag_for(
                            "bbbbbbbbbbbbbbbb",
                            &harness_hash("old-other"),
                            now - 8 * 24 * 60 * 60
                        )
                    ),
                    assembled: Vec::new(),
                },
                StaleTemplate {
                    reference: format!(
                        "{REPOSITORY}:{}",
                        tag_for(&d, &harness_hash("shared"), now - 200)
                    ),
                    assembled: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn argv_are_exact() {
        assert_eq!(list_argv(), vec!["--no-input", "template", "ls"]);
        assert_eq!(
            load_argv(Path::new("/tmp/template.tar")),
            vec!["--no-input", "template", "load", "/tmp/template.tar"]
        );
        assert_eq!(
            rm_argv("ajax-sbx:abc"),
            vec!["--no-input", "template", "rm", "--force", "ajax-sbx:abc"]
        );
    }

    #[test]
    fn harness_packages_match_agent_dockerfile_minus_devcontainers() {
        fn harness_packages(dockerfile: &str) -> Vec<&str> {
            let start = dockerfile
                .split_once("ARG AJAX_HARNESSES=\"")
                .map_or("", |(_, rest)| rest);
            let packages = start.split_once('"').map_or("", |(packages, _)| packages);
            packages
                .split_whitespace()
                .filter(|package| *package != "\\")
                .collect()
        }
        let expected: Vec<&str> = harness_packages(AGENT_DOCKERFILE)
            .into_iter()
            .filter(|package| !package.starts_with("@devcontainers/cli@"))
            .collect();
        assert_eq!(harness_packages(DOCKERFILE), expected);
    }

    #[test]
    fn dockerfile_pins_path_for_login_shells() {
        assert!(DOCKERFILE.contains(
            "RUN printf 'export PATH=\"%s\"\\n' \"$PATH\" > /etc/profile.d/ajax-path.sh"
        ));
    }
}
