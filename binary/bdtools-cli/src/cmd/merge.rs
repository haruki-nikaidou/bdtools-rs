//! `bdtools merge`: muxes tracks from several files.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use bdtools::attachment::AttachmentSpec;
use bdtools::av;
use bdtools::chapters::generate::GenerateMode;
use bdtools::context::{AppInfo, Context};
use bdtools::error::Error;
use bdtools::lang::{self, Normalize, Tables};
use bdtools::mux::merge;
use bdtools::mux::options::{
    FileOptions, GlobalOptions, InputSpec, LinkOptions, MergeJob, TrackOptions, TrackSel, parse,
};
use bdtools::rng::UidSource;
use clap::{ArgMatches, FromArgMatches as _};

use crate::cli::merge::{MergeArgs, TRACK_FLAGS};
use crate::cmd::finish_reported;
use crate::fail;
use crate::ordered::{Occurrence, occurrences};
use crate::term::reporter::ConsoleReporter;

/// The options for the next input, apart from those for its tracks.
const FILE_OPTIONS: [&str; 22] = [
    "audio_tracks",
    "video_tracks",
    "subtitle_tracks",
    "button_tracks",
    "track_tags",
    "attachments",
    "no_audio",
    "no_video",
    "no_subtitles",
    "no_buttons",
    "no_track_tags",
    "no_chapters",
    "no_attachments",
    "no_global_tags",
    "regenerate_track_uids",
    "chapter_sync",
    "playlist",
    "angle",
    "keep_last_chapter",
    "title_from_disc",
    "attach_disc_cover",
    "keep_dolby_vision_layers_separate",
];

const ATTACHMENT_OPTIONS: [&str; 5] = [
    "attach_file",
    "attach_file_once",
    "attachment_name",
    "attachment_mime_type",
    "attachment_description",
];

/// `matches` are those of the subcommand.
pub fn run(matches: &ArgMatches) -> ExitCode {
    run_with(matches, &TRACK_FLAGS.map(|flag| flag.name), None)
}

/// Runs a subcommand with the arguments of `merge`. `track_flags` are its options for tracks, and
/// `threads` is the number of threads for encoding.
pub fn run_with(matches: &ArgMatches, track_flags: &[&str], threads: Option<u32>) -> ExitCode {
    let langs = Tables::builtin();
    let job = match job(matches, track_flags, threads, &langs) {
        Ok(job) => job,
        Err(message) => return fail(&message),
    };
    let global = &job.global;
    av::init(global.verbose);
    let redirect = global.redirect_output.as_deref();
    let mut reporter = match ConsoleReporter::new(global.quiet, redirect) {
        Ok(reporter) => reporter,
        Err(err) => return fail(&format!("cannot write the messages: {err}")),
    };
    let mut ctx = Context {
        langs: &langs,
        uids: UidSource::Os,
        cancel: &AtomicBool::new(false),
        now: Some(jiff::Timestamp::now()),
        app: AppInfo::default(),
    };
    let result = merge(&job, &mut ctx, &mut reporter);
    finish_reported(result.map(|_| ()), &mut reporter)
}

/// Turns the command line into a job. The error is a message about wrong usage.
pub fn job(
    matches: &ArgMatches,
    track_flags: &[&str],
    threads: Option<u32>,
    tables: &Tables,
) -> Result<MergeJob, String> {
    let args = MergeArgs::from_arg_matches(matches).map_err(|err| err.to_string())?;
    let message = |err: Error| err.to_string();
    let global = global_options(&args, threads, tables).map_err(message)?;
    let normalize = global.normalize_language_ietf;
    let inputs = inputs(&args, matches, track_flags, tables, normalize)?;
    let uid = |text: &Option<String>| {
        let uid = text.as_deref().map(parse::segment_uid).transpose()?;
        uid.map(|uid| uid.resolve()).transpose()
    };
    let list = |text: &Option<String>| text.clone();
    Ok(MergeJob {
        output: args.output.clone(),
        inputs,
        attachments: attachments(&args, matches)?,
        track_order: list(&args.track_order)
            .map_or(Ok(Vec::new()), |text| parse::track_order(&text))
            .map_err(message)?,
        append_to: list(&args.append_to)
            .map_or(Ok(Vec::new()), |text| parse::append_to(&text))
            .map_err(message)?,
        split: parsed(args.split.as_deref(), parse::split).map_err(message)?,
        link: LinkOptions {
            link: args.link,
            previous: uid(&args.link_to_previous).map_err(message)?,
            next: uid(&args.link_to_next).map_err(message)?,
        },
        global,
    })
}

/// Parses an option if it was given.
fn parsed<T>(
    text: Option<&str>,
    parse: impl Fn(&str) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    text.map(parse).transpose()
}

fn global_options(
    args: &MergeArgs,
    threads: Option<u32>,
    tables: &Tables,
) -> Result<GlobalOptions, Error> {
    let normalize = parsed(args.normalize_language_ietf.as_deref(), parse::normalize)?;
    let normalize = normalize.unwrap_or_default();
    let language = |text: &str| lang::parse(text, tables, normalize);
    let mut segment_uid = Vec::new();
    if let Some(text) = &args.segment_uid {
        for uid in parse::segment_uids(text)? {
            segment_uid.push(uid.resolve()?);
        }
    }
    Ok(GlobalOptions {
        webm: args.webm,
        title: args.title.clone(),
        default_language: parsed(args.default_language.as_deref(), language)?,
        segmentinfo: args.segmentinfo.clone(),
        segment_uid,
        chapters: args.chapters.clone(),
        chapter_language: parsed(args.chapter_language.as_deref(), language)?,
        chapter_charset: args.chapter_charset.clone(),
        generate_chapters: parsed(args.generate_chapters.as_deref(), GenerateMode::parse)?,
        generate_chapters_name_template: args.generate_chapters_name_template.clone(),
        cue_chapter_name_format: args.cue_chapter_name_format.clone(),
        global_tags: args.global_tags.clone(),
        cluster_length: parsed(args.cluster_length.as_deref(), parse::cluster_length)?,
        clusters_in_meta_seek: args.clusters_in_meta_seek,
        timestamp_scale: parsed(args.timestamp_scale.as_deref(), parse::timestamp_scale)?,
        enable_durations: args.enable_durations,
        no_cues: args.no_cues,
        no_date: args.no_date,
        date: parsed(args.date.as_deref(), parse::date)?,
        disable_track_statistics_tags: args.disable_track_statistics_tags,
        disable_language_ietf: args.disable_language_ietf,
        normalize_language_ietf: normalize,
        stop_after_video_ends: args.stop_after_video_ends,
        deterministic: args.deterministic.as_deref().map(parse::seed),
        split_max_files: args.split_max_files,
        append_mode: parsed(args.append_mode.as_deref(), parse::append_mode)?.unwrap_or_default(),
        enable_legacy_font_mime_types: args.enable_legacy_font_mime_types,
        abort_on_warnings: args.abort_on_warnings,
        quiet: args.quiet,
        verbose: args.verbose,
        redirect_output: args.redirect_output.clone(),
        no_bom: args.no_bom,
        flush_on_close: args.flush_on_close,
        probe_range_percentage: parsed(
            args.probe_range_percentage.as_deref(),
            parse::probe_range_percentage,
        )?,
        threads,
    })
}

/// The files to attach, with the options in front of each.
fn attachments(args: &MergeArgs, matches: &ArgMatches) -> Result<Vec<AttachmentSpec>, String> {
    let mut attachments = Vec::new();
    let mut next = AttachmentSpec::default();
    for Occurrence { id, value, .. } in occurrences(matches, &ATTACHMENT_OPTIONS) {
        match id {
            "attachment_name" => next.name = Some(args.attachment_name[value].clone()),
            "attachment_mime_type" => next.mime = Some(args.attachment_mime_type[value].clone()),
            "attachment_description" => {
                next.description = Some(args.attachment_description[value].clone());
            }
            _ => {
                let first_file_only = id == "attach_file_once";
                let files = if first_file_only {
                    &args.attach_file_once
                } else {
                    &args.attach_file
                };
                attachments.push(AttachmentSpec {
                    path: files[value].clone(),
                    first_file_only,
                    ..std::mem::take(&mut next)
                });
            }
        }
    }
    if next != AttachmentSpec::default() {
        return Err("an --attachment-... option needs an --attach-file behind it".to_owned());
    }
    Ok(attachments)
}

/// The inputs, each with the options in front of it.
fn inputs(
    args: &MergeArgs,
    matches: &ArgMatches,
    track_flags: &[&str],
    tables: &Tables,
    normalize: Normalize,
) -> Result<Vec<InputSpec>, String> {
    let mut ids = vec!["inputs"];
    ids.extend(FILE_OPTIONS);
    ids.extend(track_flags);
    let track_values = |id: &str, value: usize| -> &String {
        let values = matches.get_many::<String>(id);
        values
            .and_then(|mut values| values.nth(value))
            .expect("every occurrence has a value")
    };
    let mut list = InputList::default();
    for Occurrence { id, value, .. } in occurrences(matches, &ids) {
        if id == "inputs" {
            list.word(&args.inputs[value])?;
            continue;
        }
        let flag = format!("--{}", id.replace('_', "-"));
        list.option(&flag)?;
        let result = if FILE_OPTIONS.contains(&id) {
            set_file_option(&mut list.file, args, id, value, tables, normalize)
        } else {
            let text = track_values(id, value);
            parse::track_option(id, text, tables, normalize)
                .map(|(selection, options)| list.tracks.push((selection, options)))
        };
        result.map_err(|err| format!("{flag}: {err}"))?;
    }
    list.finish()
}

fn set_file_option(
    file: &mut FileOptions,
    args: &MergeArgs,
    id: &str,
    value: usize,
    tables: &Tables,
    normalize: Normalize,
) -> Result<(), Error> {
    let tracks = |texts: &[String]| parse::track_list(&texts[value], tables, normalize).map(Some);
    match id {
        "audio_tracks" => file.audio_tracks = tracks(&args.audio_tracks)?,
        "video_tracks" => file.video_tracks = tracks(&args.video_tracks)?,
        "subtitle_tracks" => file.subtitle_tracks = tracks(&args.subtitle_tracks)?,
        "button_tracks" => file.button_tracks = tracks(&args.button_tracks)?,
        "track_tags" => file.track_tags = tracks(&args.track_tags)?,
        "attachments" => {
            file.attachments = Some(parse::attachment_list(&args.attachments[value])?);
        }
        "no_audio" => file.no_audio = true,
        "no_video" => file.no_video = true,
        "no_subtitles" => file.no_subtitles = true,
        "no_buttons" => file.no_buttons = true,
        "no_track_tags" => file.no_track_tags = true,
        "no_chapters" => file.no_chapters = true,
        "no_attachments" => file.no_attachments = true,
        "no_global_tags" => file.no_global_tags = true,
        "regenerate_track_uids" => file.regenerate_track_uids = true,
        "chapter_sync" => file.chapter_sync = Some(parse::sync(&args.chapter_sync[value])?),
        "playlist" => file.playlist = Some(args.playlist[value].clone()),
        "angle" => file.angle = args.angle[value],
        "keep_last_chapter" => file.keep_last_chapter = true,
        "title_from_disc" => file.title_from_disc = true,
        "attach_disc_cover" => file.attach_disc_cover = true,
        "keep_dolby_vision_layers_separate" => file.keep_dolby_vision_layers_separate = true,
        other => unreachable!("{other} is not in the list of file options"),
    }
    Ok(())
}

/// Which brackets are open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Group {
    #[default]
    None,
    /// `[ a b ]`: every file after the first is appended.
    Append { is_first: bool },
    /// `( a b )`: the files so far.
    Concatenate { paths: Vec<PathBuf> },
}

/// Builds the inputs from the words of the command line.
#[derive(Default)]
struct InputList {
    inputs: Vec<InputSpec>,
    /// The options for the next input.
    file: FileOptions,
    tracks: Vec<(TrackSel, TrackOptions)>,
    /// The last option that waits for an input.
    waiting: Option<String>,
    group: Group,
    /// A `+` stands in front of the next input.
    append: bool,
}

impl InputList {
    /// Notes that an option is about to be added.
    fn option(&mut self, flag: &str) -> Result<(), String> {
        if matches!(self.group, Group::Concatenate { .. }) {
            return Err(format!("{flag} must stand in front of the '('"));
        }
        self.waiting = Some(flag.to_owned());
        Ok(())
    }

    /// Takes a file name or one of `+ [ ] ( )`.
    fn word(&mut self, word: &OsString) -> Result<(), String> {
        match (word.to_str(), &mut self.group) {
            (Some(")"), Group::Concatenate { paths }) => {
                if paths.is_empty() {
                    return Err("there is no file between '(' and ')'".to_owned());
                }
                let paths = std::mem::take(paths);
                self.group = Group::None;
                self.push(paths)
            }
            (_, Group::Concatenate { paths }) => {
                paths.push(word.into());
                Ok(())
            }
            (Some("("), Group::None) => {
                self.group = Group::Concatenate { paths: Vec::new() };
                Ok(())
            }
            (Some("["), Group::None) => {
                self.group = Group::Append { is_first: true };
                Ok(())
            }
            (Some("]"), Group::Append { is_first }) => {
                if *is_first {
                    return Err("there is no file between '[' and ']'".to_owned());
                }
                self.group = Group::None;
                Ok(())
            }
            (Some(bracket @ ("(" | ")" | "[" | "]")), _) => {
                Err(format!("there must be no '{bracket}' here"))
            }
            (Some("+"), _) => {
                self.append = true;
                Ok(())
            }
            (Some(text), _) if text.starts_with('+') => {
                self.append = true;
                self.push(vec![text[1..].into()])
            }
            _ => self.push(vec![word.into()]),
        }
    }

    fn push(&mut self, paths: Vec<PathBuf>) -> Result<(), String> {
        let mut append = std::mem::take(&mut self.append);
        if let Group::Append { is_first } = &mut self.group {
            append |= !*is_first;
            *is_first = false;
        }
        if append && self.inputs.is_empty() {
            return Err(format!(
                "there is no input that {} can be appended to",
                paths[0].display()
            ));
        }
        let file = std::mem::take(&mut self.file);
        file.check().map_err(|err| err.to_string())?;
        self.waiting = None;
        self.inputs.push(InputSpec {
            paths,
            append,
            file,
            tracks: std::mem::take(&mut self.tracks),
        });
        Ok(())
    }

    fn finish(self) -> Result<Vec<InputSpec>, String> {
        if let Some(flag) = self.waiting {
            return Err(format!("{flag} needs an input behind it"));
        }
        if self.append {
            return Err("there is no input behind the '+'".to_owned());
        }
        match self.group {
            Group::None => Ok(self.inputs),
            Group::Append { .. } => Err("the ']' is missing".to_owned()),
            Group::Concatenate { .. } => Err("the ')' is missing".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use bdtools::matroska::writer::Compression;
    use bdtools::mux::options::{AppendMapping, SplitSpec, TimestampScale};
    use clap::CommandFactory as _;

    use super::*;
    use crate::cli::Cli;

    fn parse_job(args: &[&str]) -> Result<MergeJob, String> {
        let start = ["bdtools", "merge", "-o", "out.mkv"];
        let matches = Cli::command()
            .try_get_matches_from(start.iter().chain(args))
            .map_err(|err| err.to_string())?;
        let matches = matches.subcommand_matches("merge").expect("matches");
        let flags = TRACK_FLAGS.map(|flag| flag.name);
        job(matches, &flags, None, &Tables::builtin())
    }

    fn paths(input: &InputSpec) -> Vec<&str> {
        let paths = input.paths.iter();
        paths.map(|path| path.to_str().expect("UTF-8")).collect()
    }

    #[test]
    fn options_apply_to_the_next_input_only() {
        let job = parse_job(&[
            "--track-name",
            "0:first",
            "-A",
            "--title",
            "T",
            "a.mkv",
            "b.mkv",
            "-a",
            "!1",
            "--track-name",
            "0:third",
            "--compression",
            "-1:zlib",
            "-y",
            "-1:-200",
            "--chapter-sync",
            "-5",
            "c.mkv",
        ])
        .expect("a job");
        let [a, b, c] = &job.inputs[..] else {
            panic!("{} inputs", job.inputs.len());
        };
        assert!(a.file.no_audio);
        assert_eq!(a.track_options(0).track_name.as_deref(), Some("first"));
        assert_eq!(paths(b), ["b.mkv"]);
        assert_eq!(b.file, FileOptions::default());
        assert!(b.tracks.is_empty());
        assert!(!c.file.no_audio);
        assert!(c.file.audio_tracks.as_ref().expect("a list").exclude);
        assert_eq!(c.file.chapter_sync.expect("a sync").offset, -5_000_000);
        let options = c.track_options(0);
        assert_eq!(options.track_name.as_deref(), Some("third"));
        assert_eq!(options.compression, Some(Compression::Zlib));
        assert_eq!(options.sync.expect("a sync").offset, -200_000_000);
        assert_eq!(job.global.title.as_deref(), Some("T"));
    }

    #[test]
    fn disc_options_apply_to_the_next_input_only() {
        let job = parse_job(&[
            "--playlist",
            "800",
            "--angle",
            "2",
            "--keep-last-chapter",
            "--title-from-disc",
            "disc",
            "--attach-disc-cover",
            "--keep-dolby-vision-layers-separate",
            "other",
            "third",
        ])
        .expect("a job");
        let files: Vec<&FileOptions> = job.inputs.iter().map(|input| &input.file).collect();
        let first = FileOptions {
            playlist: Some("800".to_owned()),
            angle: 2,
            keep_last_chapter: true,
            title_from_disc: true,
            ..FileOptions::default()
        };
        let second = FileOptions {
            attach_disc_cover: true,
            keep_dolby_vision_layers_separate: true,
            ..FileOptions::default()
        };
        assert_eq!(files, [&first, &second, &FileOptions::default()]);
        assert!(parse_job(&["--angle", "0", "disc"]).is_err());
        assert!(parse_job(&["disc", "--playlist", "800"]).is_err());
    }

    #[test]
    fn words_group_the_inputs() {
        let shape = |args: &[&str]| -> Result<Vec<(Vec<String>, bool)>, String> {
            let job = parse_job(args)?;
            let inputs = job.inputs.iter();
            Ok(inputs
                .map(|input| {
                    let paths = paths(input).into_iter().map(str::to_owned);
                    (paths.collect(), input.append)
                })
                .collect())
        };
        let file = |name: &str, append| (vec![name.to_owned()], append);
        assert_eq!(
            shape(&["a", "+", "b", "+c", "d"]),
            Ok(vec![
                file("a", false),
                file("b", true),
                file("c", true),
                file("d", false),
            ])
        );
        assert_eq!(
            shape(&["[", "a", "b", "c", "]", "d", "+", "(", "e", "+f", ")"]),
            Ok(vec![
                file("a", false),
                file("b", true),
                file("c", true),
                file("d", false),
                (vec!["e".to_owned(), "+f".to_owned()], true),
            ])
        );
        for args in [
            &["+", "a"][..],
            &["+a"],
            &["a", "+"],
            &["[", "a"],
            &["(", "a"],
            &["(", ")"],
            &["[", "]"],
            &["a", "]"],
            &["a", ")"],
            &["[", "(", "a", ")", "]"],
            &["(", "a", "-A", "b", ")"],
        ] {
            assert!(shape(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn an_option_behind_the_last_input_is_refused() {
        for args in [
            &["a", "--sync", "0:5"][..],
            &["a", "-A"],
            &["a", "--attachment-name", "x"],
        ] {
            let err = parse_job(args).expect_err("nothing to apply to");
            assert!(err.contains("behind it"), "{err}");
        }
        let err = parse_job(&["-A", "-a", "1", "a"]).expect_err("a conflict");
        assert!(err.contains("--no-audio"), "{err}");
        let err = parse_job(&["--cropping", "0:1", "a"]).expect_err("a bad value");
        assert!(err.contains("--cropping"), "{err}");
    }

    #[test]
    fn attachment_options_apply_to_the_next_attachment() {
        let job = parse_job(&[
            "--attachment-name",
            "n",
            "--attachment-description",
            "d",
            "--attach-file-once",
            "x",
            "--attachment-mime-type",
            "a/b",
            "--attach-file",
            "y",
            "a",
        ])
        .expect("a job");
        let expected = [
            AttachmentSpec {
                path: "x".into(),
                name: Some("n".to_owned()),
                description: Some("d".to_owned()),
                first_file_only: true,
                ..AttachmentSpec::default()
            },
            AttachmentSpec {
                path: "y".into(),
                mime: Some("a/b".to_owned()),
                ..AttachmentSpec::default()
            },
        ];
        assert_eq!(job.attachments, expected);
    }

    #[test]
    fn global_options_are_parsed_and_the_last_one_wins() {
        let job = parse_job(&[
            "--timestamp-scale",
            "-1",
            "--split",
            "5s",
            "--append-to",
            "1:0:0:0",
            "--track-order",
            "0:1",
            "--title",
            "one",
            "--title",
            "two",
            "--segment-uid",
            "00000000000000000000000000000001",
            "a",
        ])
        .expect("a job");
        assert_eq!(
            job.global.timestamp_scale,
            Some(TimestampScale::AudioSample)
        );
        assert_eq!(job.split, Some(SplitSpec::Duration(5_000_000_000)));
        let mapping = AppendMapping {
            src_input: 1,
            src_tid: 0,
            dst_input: 0,
            dst_tid: 0,
        };
        assert_eq!(job.append_to, [mapping]);
        assert_eq!(job.track_order, [(0, 1)]);
        assert_eq!(job.global.title.as_deref(), Some("two"));
        assert_eq!(job.global.segment_uid[0][15], 1);
    }

    #[test]
    fn every_track_flag_is_known_to_the_library() {
        let tables = Tables::builtin();
        for flag in TRACK_FLAGS {
            // The value is wrong for some, but the name must not be.
            let result = parse::track_option(flag.name, "0:1", &tables, Normalize::Canonical);
            let message = result.map_or_else(|err| err.to_string(), |_| String::new());
            assert!(!message.contains("is not a track option"), "{message}");
        }
    }
}
