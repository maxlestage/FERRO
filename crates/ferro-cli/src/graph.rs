//! `ferro graph`: all that is installed, what needs what, and what stands out.

use ferro_core::{
    CaskOptions, Error, Ferro, Graph, GraphPackage, Leaving, Retirement, Source, Summary,
    UpgradeImpact,
};
use serde_json::json;

use crate::args::{GraphArgs, GraphFormat};
use crate::output::{Output, say};

/// Longer than this, a graph is not drawn unless asked: a line for each package
/// nothing needs says more.
const DRAWN: usize = 40;
/// How many of the most shared packages are shown.
const SHARED: usize = 10;
/// How many names a line shows.
const NAMES: usize = 5;
/// What Mermaid draws unless it is set otherwise.
const MERMAID_LINKS: usize = 500;
const MERMAID_TEXT: usize = 50_000;

pub fn run(ferro: &Ferro, asked: &GraphArgs, out: &Output) -> Result<(), Error> {
    if asked.upgrade {
        // As `ferro upgrade` would do here.
        let impact = ferro.upgrade_impact(&asked.packages, &options(out.can_ask()))?;
        if out.json {
            out.json(&impact);
        } else {
            show_impact(&impact, out);
        }
        return Ok(());
    }
    let whole = ferro.graph(&asked.packages)?;
    let ids = asked.packages.iter().map(|n| ferro.graph_id(&whole, n));
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    // What stands out is worked out on the whole: what is shown is only a part of it.
    let summary = whole.summary();
    let (graph, summary) = match ids.is_empty() {
        true => (whole.clone(), summary),
        false => {
            let graph = whole.around(&ids, asked.reverse);
            let summary = summary.about(&graph);
            (graph, summary)
        }
    };
    match asked.format {
        _ if out.json => json(&graph, &summary),
        Some(GraphFormat::Json) => json(&graph, &summary),
        Some(GraphFormat::Dot) => say(&graph.dot()),
        Some(GraphFormat::Mermaid) => {
            let text = graph.mermaid();
            if graph.links.len() > MERMAID_LINKS || text.len() > MERMAID_TEXT {
                out.warning(&format!(
                    "Mermaid draws no more than {MERMAID_LINKS} links and {MERMAID_TEXT} \
                     characters unless its `maxEdges` and `maxTextSize` are raised: name \
                     packages to draw less, or use `--format dot`"
                ));
            }
            say(&text);
        }
        None => {
            show(&graph, &ids, asked, out);
            stand_out(&whole, &graph, &summary, asked.reverse, out);
            crate::sbom::hint_left_out(&graph.passed_over, out);
        }
    }
    Ok(())
}

/// What `ferro upgrade` lets applications do, when the user accepts it or can be asked.
pub fn options(consent: bool) -> CaskOptions {
    CaskOptions {
        administrator: consent,
        vendor_programs: consent,
        ..CaskOptions::default()
    }
}

fn json(graph: &Graph, summary: &Summary) {
    let mut value = json!(graph);
    value["summary"] = json!(summary);
    value["homebrew_left_out"] = crate::sbom::left_out(&graph.passed_over);
    say(&format!("{value:#}\n"));
}

/// `a, b, c and 4 more`.
fn few(names: &[impl AsRef<str>]) -> String {
    let shown = match names.len() {
        // One left out would take as much room as its name.
        all if all <= NAMES + 1 => all,
        _ => NAMES,
    };
    let list: Vec<&str> = names[..shown].iter().map(AsRef::as_ref).collect();
    match names.len() - shown {
        0 => list.join(", "),
        more => format!("{} and {more} more", list.join(", ")),
    }
}

fn count(number: usize, one: &str, several: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { several })
}

/// The name of a package, its id when another one has the same.
fn called<'a>(graph: &'a Graph, id: &'a str) -> &'a str {
    let Some(package) = graph.package(id) else {
        return id;
    };
    let mut others = graph.packages.iter().filter(|p| p.name == package.name);
    match others.nth(1) {
        Some(_) => id,
        None => &package.name,
    }
}

/// Lines in two columns.
fn columns(rows: &[(&str, String)]) -> Vec<String> {
    let width = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    let line = |(name, text): &(&str, String)| format!("{name:<width$}  {text}");
    rows.iter().map(line).collect()
}

/// How many packages, and from where.
fn title(graph: &Graph) -> String {
    let there = graph.packages.iter().filter(|p| p.installed);
    let (beside, there): (Vec<&GraphPackage>, Vec<_>) = there.partition(|p| p.beside);
    let casks = there.iter().filter(|p| p.origin() == Some("homebrew cask"));
    let casks = casks.count();
    let own = there.iter().filter(|p| p.source == Source::Ferro).count();
    let theirs = there.len() - own - casks;
    let mut origins = Vec::new();
    for (number, what) in [
        (own, "of FERRO"),
        (theirs, "of Homebrew"),
        (
            casks,
            match casks {
                1 => "application of Homebrew",
                _ => "applications of Homebrew",
            },
        ),
    ] {
        if number > 0 {
            origins.push(format!("{number} {what}"));
        }
    }
    let asked = there.iter().filter(|p| p.explicit).count();
    let mut title = format!(
        "{}{}: {asked} asked for, {}",
        count(there.len(), "package", "packages"),
        match origins.len() {
            0 => String::new(),
            1 if own > 0 => String::new(),
            _ => format!(" ({})", origins.join(", ")),
        },
        count(graph.links.len(), "link", "links"),
    );
    if !beside.is_empty() {
        let beside = count(beside.len(), "version", "versions");
        title.push_str(&format!(", {beside} kept beside"));
    }
    title
}

/// What is said beside a package at the top of a tree.
fn note(package: &GraphPackage) -> String {
    let mut note = String::new();
    if let Some(origin) = package.comes_from() {
        note.push_str(&format!("  ({origin})"));
    }
    if package.installed && !package.explicit {
        note.push_str("  (dependency)");
    }
    if package.beside {
        note.push_str("  (kept beside)");
    }
    if package.pinned {
        note.push_str("  (pinned)");
    }
    note
}

fn show(graph: &Graph, ids: &[String], asked: &GraphArgs, out: &Output) {
    if graph.is_empty() {
        out.line("Nothing is installed.");
        return;
    }
    out.line(&out.paint_bold(&title(graph)));
    out.line("");
    let tops: Vec<&GraphPackage> = match ids.is_empty() {
        true => graph.roots(),
        false => ids.iter().filter_map(|id| graph.package(id)).collect(),
    };
    let top_ids: Vec<&str> = tops.iter().map(|p| p.id.as_str()).collect();
    let trees = graph.trees(&top_ids, asked.reverse);
    let trees = tops.iter().zip(&trees);
    let lines: Vec<String> = trees
        .flat_map(|(package, tree)| out.drawn(tree, &note(package)))
        .collect();
    if asked.tree || !ids.is_empty() || lines.len() <= DRAWN {
        for line in &lines {
            out.line(line);
        }
    } else {
        for package in tops {
            out.line(&line(graph, package));
        }
        out.hint("\n`ferro graph --tree` draws all of it, `ferro graph <package>` what one needs.");
    }
}

/// A package nothing needs, on a line: what it needs itself, and how many in all.
fn line(graph: &Graph, package: &GraphPackage) -> String {
    let version = package.version.as_deref().unwrap_or("?");
    let mut line = format!("{:<22} {version:<12}{}", package.name, note(package));
    let links = graph.links.iter().filter(|link| link.from == package.id);
    let needs: Vec<&str> = links.map(|link| called(graph, &link.to)).collect();
    if !needs.is_empty() {
        let id = std::slice::from_ref(&package.id);
        let all = graph.around(id, false).packages.len() - 1;
        line.push_str(&format!("  → {}", few(&needs)));
        if all > needs.len() {
            line.push_str(&format!(" ({all} in all)"));
        }
    }
    line.trim_end().to_owned()
}

/// A part of an answer, if it has something to say.
fn part(title: &str, lines: Vec<String>, out: &Output) {
    if !lines.is_empty() {
        out.line("");
        out.line(&out.paint_bold(title));
        for line in lines {
            out.line(&format!("  {line}"));
        }
    }
}

/// The part about packages on their way out: why, until when, and who needs them, called as
/// they are here.
fn leaving<'a>(
    packages: impl Iterator<Item = (&'a str, &'a Retirement, Vec<String>)>,
    out: &Output,
) {
    let rows = packages.map(|(called, retired, needed_by)| {
        let mut text = retired.to_string();
        if !needed_by.is_empty() {
            text.push_str(&format!(" (needed by {})", few(&needed_by)));
        }
        (called, text)
    });
    let lines = columns(&rows.collect::<Vec<_>>());
    part("On their way out", lines, out);
}

/// The same for `ferro outdated`, which has the details of what other commands count or name.
pub fn on_their_way_out(packages: &[Leaving], out: &Output) {
    let packages = packages.iter();
    leaving(
        packages.map(|p| (p.called.as_str(), &p.retired, p.needed_by.clone())),
        out,
    );
}

/// The parts of the summary that have something to say. `graph`: all that is installed;
/// `shown`: the part of it that was asked for.
fn stand_out(graph: &Graph, shown: &Graph, summary: &Summary, reverse: bool, out: &Output) {
    let names = |ids: &'_ [String]| -> Vec<String> {
        let names = ids.iter().map(|id| called(graph, id).to_owned());
        names.collect()
    };
    let part = |title: &str, lines: Vec<String>| part(title, lines, out);
    // What needs a package is above, already in full.
    if !reverse {
        let title = match summary.shared.len() {
            all if all > SHARED => format!("Most shared ({SHARED} of {all})"),
            _ => "Shared".to_owned(),
        };
        let rows = summary.shared.iter().take(SHARED).map(|shared| {
            let mut text = format!("needed by {}", shared.needed_by);
            if shared.needed_by > shared.directly {
                text.push_str(&format!(", {} of them directly", shared.directly));
            }
            (called(graph, &shared.package), text)
        });
        part(&title, columns(&rows.collect::<Vec<_>>()));
    }
    if !summary.unneeded.is_empty() {
        part(
            "Nothing needs them any more (`ferro autoremove` removes them)",
            vec![names(&summary.unneeded).join(", ")],
        );
    }
    let rows = summary.stays.iter().filter_map(|id| {
        let reason = graph.package(id)?.stays.clone()?;
        Some((called(graph, id), reason))
    });
    part(
        "Nothing needs them any more, but they stay",
        columns(&rows.collect::<Vec<_>>()),
    );
    let needed_by = |by: &[String]| format!("needed by {}", few(&names(by)));
    let rows = summary.missing.iter();
    let rows = rows.map(|m| (called(graph, &m.package), needed_by(&m.needed_by)));
    part("Not installed", columns(&rows.collect::<Vec<_>>()));
    let rows = summary.refused.iter().map(|link| {
        let there = graph.package(&link.to).and_then(|p| p.version.as_deref());
        let text = format!(
            "{} is installed, {} needs {}",
            there.unwrap_or("?"),
            called(graph, &link.from),
            link.requirement.as_deref().unwrap_or("another one")
        );
        (called(graph, &link.to), text)
    });
    part(
        "At a version that is not accepted",
        columns(&rows.collect::<Vec<_>>()),
    );
    let cycles = summary.cycles.iter().map(|cycle| {
        let mut names = names(cycle);
        names.extend(names.first().cloned());
        names.join(" → ")
    });
    part("In a circle", cycles.collect());
    let retired = summary.retired.iter().filter_map(|needed| {
        let retired = graph.package(&needed.package)?.retired.as_ref()?;
        let called = called(graph, &needed.package);
        Some((called, retired, names(&needed.needed_by)))
    });
    leaving(retired, out);
    let homebrew = |p: &GraphPackage| p.installed && p.source == Source::Homebrew;
    if shown.catalog.is_none() && shown.packages.iter().any(homebrew) {
        out.hint(
            "\nHomebrew's catalog is not there, or cannot be read, so what is on its way out of \
             Homebrew is not known: `ferro update homebrew` downloads it.",
        );
    }
}

/// `ferro graph --upgrade`, and the part of Homebrew in `ferro upgrade --explain`.
pub fn show_impact(impact: &UpgradeImpact, out: &Output) {
    if impact.changes.is_empty() {
        // Without the catalog, the note says that it is not known.
        if !impact.without_catalog {
            out.line("Nothing to upgrade: nothing changes for the others.");
        }
    } else {
        let others = impact.changes.iter().filter(|c| !c.asked);
        out.line(&out.paint_bold(&format!(
            "{} would be upgraded{}",
            count(impact.changes.len(), "package", "packages"),
            match others.count() {
                0 => String::new(),
                others => format!(", {others} of them because of the others"),
            }
        )));
    }
    let (matter, alone): (Vec<_>, Vec<_>) = impact.changes.iter().partition(|c| c.matters());
    for change in matter {
        out.line("");
        let revision = if change.revision {
            "  (built again)"
        } else {
            ""
        };
        out.line(&format!(
            "{} {} → {}{revision}",
            out.paint_bold(&change.package),
            change.from,
            change.to
        ));
        for effect in change.effects() {
            out.line(&format!("   · {effect}"));
        }
    }
    if !alone.is_empty() {
        out.line("");
        out.line(&out.paint_bold("Used by nothing else"));
        let rows = alone.iter().map(|change| {
            let major = if change.major { "  (major)" } else { "" };
            let mut text = format!("{} → {}{major}", change.from, change.to);
            if let Some(reason) = change.reason() {
                text.push_str(&format!("  {reason}"));
            }
            (change.package.as_str(), text)
        });
        for line in columns(&rows.collect::<Vec<_>>()) {
            out.line(&format!("  {line}"));
        }
    }
    if !impact.installs.is_empty() {
        out.line("");
        out.line(&out.paint_bold("Installed with them"));
        let rows = impact.installs.iter().map(|new| {
            let mut text = new.version.clone();
            if !new.needed_by.is_empty() {
                text.push_str(&format!("  needed by {}", few(&new.needed_by)));
            }
            (new.package.as_str(), text)
        });
        for line in columns(&rows.collect::<Vec<_>>()) {
            out.line(&format!("  {line}"));
        }
    }
    let first = impact.changes.is_empty() && impact.without_catalog;
    if !(impact.held.is_empty() && impact.notes.is_empty()) && !first {
        out.line("");
    }
    for held in &impact.held {
        out.line(&format!("note: {held}"));
    }
    for note in &impact.notes {
        out.line(&format!("note: {note}"));
    }
}
