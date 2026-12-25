//! `bdtools propedit`: edits the headers of a Matroska file in place.

use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use bdtools::attachment::AttachmentSpec;
use bdtools::context::{AppInfo, Context};
use bdtools::error::Error;
use bdtools::lang::Tables;
use bdtools::propedit::selector::{AttachmentSelector, EditSelector, TagSelector};
use bdtools::propedit::{Action, AttachmentOptions, Change, Job, propedit, properties};
use bdtools::rng::UidSource;
use clap::ArgMatches;

use crate::cli::propedit::PropeditArgs;
use crate::cmd::{finish, finish_reported};
use crate::ordered::occurrences;
use crate::term::reporter::ConsoleReporter;
use crate::write_stdout;

/// The options whose order matters.
const ORDERED: [&str; 16] = [
    "edit",
    "set",
    "add",
    "delete",
    "tags",
    "chapters",
    "add_track_statistics_tags",
    "delete_track_statistics_tags",
    "add_attachment",
    "replace_attachment",
    "update_attachment",
    "delete_attachment",
    "attachment_name",
    "attachment_description",
    "attachment_mime_type",
    "attachment_uid",
];

/// `matches` are those of the subcommand.
pub fn run(args: &PropeditArgs, matches: &ArgMatches) -> ExitCode {
    if args.list_property_names {
        return write_stdout(properties::listing().as_bytes());
    }
    let actions = match actions(args, matches) {
        Ok(actions) => actions,
        Err(err) => return finish(Err(err)),
    };
    let mut reporter = match ConsoleReporter::new(false, None) {
        Ok(reporter) => reporter,
        Err(err) => return finish(Err(err.into())),
    };
    let job = Job {
        parse_mode: args.parse_mode(),
        actions,
        languages: args.languages(),
        chapter_charset: args.chapter_charset.clone(),
        legacy_font_mime_types: args.enable_legacy_font_mime_types,
    };
    let mut ctx = Context {
        langs: &Tables::builtin(),
        uids: UidSource::Os,
        cancel: &AtomicBool::new(false),
        now: Some(jiff::Timestamp::now()),
        app: AppInfo::default(),
    };
    // Without -l, clap does not accept a command line without a file.
    let path = args.file.as_deref().unwrap_or(Path::new(""));
    let result = propedit(path, &job, &mut ctx, &mut reporter);
    finish_reported(result.map(|_| ()), &mut reporter)
}

/// The actions in command-line order. A property change belongs to the `--edit` in front of it,
/// and the options for attachments to the attachment action behind them.
fn actions(args: &PropeditArgs, matches: &ArgMatches) -> Result<Vec<Action>, Error> {
    let mut actions = Vec::new();
    // The place of the last `--edit` in `actions`.
    let mut current_edit = None;
    let mut options = AttachmentOptions::default();
    for occurrence in occurrences(matches, &ORDERED) {
        let i = occurrence.value;
        match occurrence.id {
            "edit" => {
                current_edit = Some(actions.len());
                actions.push(Action::Edit {
                    selector: EditSelector::parse(&args.edit[i])?,
                    changes: Vec::new(),
                });
            }
            "set" => {
                let (name, value) = assignment("--set", &args.set[i])?;
                push_change(&mut actions, &mut current_edit, Change::Set { name, value });
            }
            "add" => {
                let (name, value) = assignment("--add", &args.add[i])?;
                push_change(&mut actions, &mut current_edit, Change::Add { name, value });
            }
            "delete" => {
                let name = args.delete[i].clone();
                push_change(&mut actions, &mut current_edit, Change::Delete { name });
            }
            "tags" => {
                let (selector, file) = TagSelector::parse(&args.tags[i])?;
                actions.push(Action::Tags { selector, file });
            }
            "chapters" => {
                let file = &args.chapters[i];
                actions.push(Action::Chapters((!file.is_empty()).then(|| file.into())));
            }
            "add_track_statistics_tags" => actions.push(Action::AddTrackStatistics),
            "delete_track_statistics_tags" => actions.push(Action::DeleteTrackStatistics),
            "add_attachment" => {
                let options = std::mem::take(&mut options);
                actions.push(Action::AddAttachment(AttachmentSpec {
                    path: args.add_attachment[i].clone(),
                    name: options.name,
                    mime: options.mime,
                    description: options.description,
                    uid: options.uid,
                    first_file_only: false,
                }));
            }
            "replace_attachment" => {
                let text = &args.replace_attachment[i];
                let (selector, file) = AttachmentSelector::parse_with_file(text)?;
                actions.push(Action::ReplaceAttachment {
                    selector,
                    file,
                    options: std::mem::take(&mut options),
                });
            }
            "update_attachment" => actions.push(Action::UpdateAttachment {
                selector: AttachmentSelector::parse(&args.update_attachment[i])?,
                options: std::mem::take(&mut options),
            }),
            "delete_attachment" => {
                let selector = AttachmentSelector::parse(&args.delete_attachment[i])?;
                actions.push(Action::DeleteAttachment(selector));
            }
            "attachment_name" => options.name = Some(args.attachment_name[i].clone()),
            "attachment_description" => {
                options.description = Some(args.attachment_description[i].clone());
            }
            "attachment_mime_type" => options.mime = Some(args.attachment_mime_type[i].clone()),
            "attachment_uid" => options.uid = Some(args.attachment_uid[i]),
            other => unreachable!("{other} is not in the list of ordered options"),
        }
    }
    if options != AttachmentOptions::default() {
        return Err(Error::Invalid(
            "an --attachment-... option needs an --add-attachment, --replace-attachment or \
             --update-attachment behind it"
                .into(),
        ));
    }
    let is_empty =
        |action: &Action| matches!(action, Action::Edit { changes, .. } if changes.is_empty());
    if actions.iter().all(is_empty) {
        return Err(Error::Invalid("no changes were asked for".into()));
    }
    Ok(actions)
}

/// Adds a change to the last `--edit`; without one, the changes apply to the Info element.
fn push_change(actions: &mut Vec<Action>, current_edit: &mut Option<usize>, change: Change) {
    let index = *current_edit.get_or_insert_with(|| {
        actions.push(Action::Edit {
            selector: EditSelector::Info,
            changes: Vec::new(),
        });
        actions.len() - 1
    });
    if let Action::Edit { changes, .. } = &mut actions[index] {
        changes.push(change);
    }
}

fn assignment(option: &str, text: &str) -> Result<(String, String), Error> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| Error::Invalid(format!("'{text}' is not NAME=VALUE ({option})")))?;
    Ok((name.to_owned(), value.to_owned()))
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory as _, FromArgMatches as _};

    use super::*;
    use crate::cli::{Cli, Command};

    fn parse(args: &[&str]) -> Result<Vec<Action>, String> {
        let args = ["bdtools", "propedit", "f.mkv"].iter().chain(args);
        let matches = Cli::command().try_get_matches_from(args).expect("parse");
        let cli = Cli::from_arg_matches(&matches).expect("typed");
        let Command::Propedit(args) = cli.command else {
            panic!("another command");
        };
        let matches = matches.subcommand_matches("propedit").expect("matches");
        actions(&args, matches).map_err(|err| err.to_string())
    }

    fn set(name: &str, value: &str) -> Change {
        Change::Set {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    fn edit(selector: &str, changes: Vec<Change>) -> Action {
        Action::Edit {
            selector: EditSelector::parse(selector).expect("a selector"),
            changes,
        }
    }

    #[test]
    fn changes_belong_to_the_edit_in_front_of_them() {
        let delete = Change::Delete {
            name: "name".to_owned(),
        };
        let add = Change::Add {
            name: "name".to_owned(),
            value: "a=b".to_owned(),
        };
        assert_eq!(
            parse(&[
                "--set", "title=x", "-e", "track:1", "-d", "name", "--tags", "all:", "-a",
                "name=a=b", "-e", "track:2", "-s", "name=",
            ]),
            Ok(vec![
                edit("info", vec![set("title", "x")]),
                edit("track:1", vec![delete, add]),
                Action::Tags {
                    selector: TagSelector::All,
                    file: None
                },
                edit("track:2", vec![set("name", "")]),
            ])
        );
    }

    #[test]
    fn attachment_options_apply_to_the_next_action_only() {
        let options = |name: Option<&str>, uid| AttachmentOptions {
            name: name.map(str::to_owned),
            uid,
            ..AttachmentOptions::default()
        };
        assert_eq!(
            parse(&[
                "--attachment-name",
                "n",
                "--add-attachment",
                "a",
                "--attachment-uid",
                "5",
                "--delete-attachment",
                "3",
                "--update-attachment",
                "1",
                "--replace-attachment",
                "2:b",
            ]),
            Ok(vec![
                Action::AddAttachment(AttachmentSpec {
                    path: "a".into(),
                    name: Some("n".to_owned()),
                    ..AttachmentSpec::default()
                }),
                Action::DeleteAttachment(AttachmentSelector::Id(3)),
                Action::UpdateAttachment {
                    selector: AttachmentSelector::Id(1),
                    options: options(None, Some(5)),
                },
                Action::ReplaceAttachment {
                    selector: AttachmentSelector::Id(2),
                    file: "b".into(),
                    options: options(None, None),
                },
            ])
        );
    }

    #[test]
    fn incomplete_requests_are_refused() {
        for args in [
            &[][..],
            &["--edit", "track:1"],
            &["--edit", "tracks", "--set", "name=x"],
            &["--set", "title"],
            &["--tags", "tags.xml"],
            &["--delete-attachment", "font.ttf"],
            &["--add-attachment", "a", "--attachment-name", "n"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
