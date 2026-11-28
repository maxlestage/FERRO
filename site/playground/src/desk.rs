//! The FERRO desk: a simulated package manager with a graphical interface. Each action
//! plays what FERRO would do, and writes the command it stands for in the terminal at
//! the bottom. Nothing leaves the page: the catalog and the operations are made up.

use egui::{
    Align, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, ProgressBar, RichText,
    ScrollArea, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

use crate::texts::{Lang, Texts};

// The colors of the site.
const INK: Color32 = Color32::from_rgb(10, 9, 8);
const PANEL: Color32 = Color32::from_rgb(21, 18, 15);
const RAISED: Color32 = Color32::from_rgb(32, 27, 22);
const LINE: Color32 = Color32::from_rgb(52, 45, 38);
const TEXT: Color32 = Color32::from_rgb(247, 242, 236);
const MUTED: Color32 = Color32::from_rgb(181, 170, 157);
const DIM: Color32 = Color32::from_rgb(133, 123, 112);
const FIRE: Color32 = Color32::from_rgb(255, 106, 31);
const AMBER: Color32 = Color32::from_rgb(255, 178, 63);
const GOLD: Color32 = Color32::from_rgb(255, 216, 154);
const OK: Color32 = Color32::from_rgb(95, 227, 155);
const ON_FIRE: Color32 = Color32::from_rgb(26, 12, 4);

/// Seconds for each step of an installation.
const STEP: f32 = 0.55;

/// A package of the made-up catalog.
struct Package {
    name: &'static str,
    /// Indexes of the packages it needs.
    needs: &'static [usize],
    /// Runs in the background once installed.
    service: bool,
    installed: bool,
    /// Installed only because another package needs it.
    as_dependency: bool,
    outdated: bool,
    pinned: bool,
    running: bool,
}

const fn package(name: &'static str, needs: &'static [usize], service: bool) -> Package {
    Package {
        name,
        needs,
        service,
        installed: false,
        as_dependency: false,
        outdated: false,
        pinned: false,
        running: false,
    }
}

/// The catalog, in the order of `Texts::packages`.
fn catalog() -> Vec<Package> {
    let mut packages = vec![
        package("git", &[3, 11], false),
        package("ripgrep", &[10], false),
        package("fd", &[], false),
        package("curl", &[11], false),
        package("node", &[11], false),
        package("python", &[11], false),
        package("jq", &[], false),
        package("postgresql", &[11], true),
        package("redis", &[11], true),
        package("nginx", &[10, 11], true),
        package("pcre2", &[], false),
        package("openssl", &[], false),
    ];
    // A machine that has already been used: something to upgrade and to list.
    for index in [4, 11] {
        packages[index].installed = true;
    }
    packages[11].as_dependency = true;
    packages[4].outdated = true;
    packages
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Catalog,
    Installed,
    Services,
    Doctor,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Work {
    Install,
    Remove,
    Upgrade,
}

/// An operation on a package, waiting or in progress.
#[derive(Clone, Copy, Debug)]
struct Task {
    package: usize,
    work: Work,
    /// Seconds since it started.
    time: f32,
    /// Asked for by the visitor (its command is written), or pulled in as a dependency.
    asked: bool,
}

impl Task {
    fn duration(&self) -> f32 {
        match self.work {
            Work::Install | Work::Upgrade => STEP * 4.0,
            Work::Remove => STEP,
        }
    }

    /// The step of the installation it is at, from 0 to 3.
    fn step(&self) -> usize {
        ((self.time / STEP) as usize).min(3)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Command,
    Step,
    Done,
    Note,
}

/// The four checks of `ferro doctor`.
const CHECKS: [&str; 4] = [
    "PATH is configured",
    "Cache is healthy",
    "No broken links",
    "Repositories are reachable",
];

pub struct Desk {
    lang: Lang,
    tab: Tab,
    query: String,
    packages: Vec<Package>,
    /// The first task is the one in progress.
    queue: Vec<Task>,
    log: Vec<(Tone, String)>,
    /// Seconds since `ferro doctor` started, when it runs or has run.
    doctor: Option<f32>,
}

impl Desk {
    pub fn new(lang: Lang) -> Self {
        let mut desk = Desk {
            lang,
            tab: Tab::Catalog,
            query: String::new(),
            packages: catalog(),
            queue: Vec::new(),
            log: Vec::new(),
            doctor: None,
        };
        desk.say(Tone::Note, "# FERRO — forge your environment");
        desk
    }

    fn t(&self) -> &'static Texts {
        self.lang.texts()
    }

    fn say(&mut self, tone: Tone, line: impl Into<String>) {
        self.log.push((tone, line.into()));
        // The terminal keeps its last lines only.
        if self.log.len() > 200 {
            self.log.drain(..50);
        }
    }

    pub fn log(&self) -> &[(Tone, String)] {
        &self.log
    }

    pub fn is_installed(&self, name: &str) -> bool {
        self.packages.iter().any(|p| p.name == name && p.installed)
    }

    pub fn is_busy(&self) -> bool {
        !self.queue.is_empty() || self.doctor.is_some_and(|t| t < CHECKS.len() as f32 * STEP)
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.packages.iter().position(|p| p.name == name)
    }

    fn queued(&self, package: usize) -> Option<&Task> {
        self.queue.iter().find(|t| t.package == package)
    }

    // ----- What the buttons do -------------------------------------------------------

    /// `ferro install <name>`: its missing dependencies first, then the package.
    pub fn install(&mut self, name: &str) {
        let Some(index) = self.index(name) else {
            return;
        };
        if self.packages[index].installed || self.queued(index).is_some() {
            return;
        }
        self.say(Tone::Command, format!("ferro install {name}"));
        let mut order = Vec::new();
        self.plan(index, &mut order);
        for package in order {
            self.queue.push(Task {
                package,
                work: Work::Install,
                time: 0.0,
                asked: package == index,
            });
        }
    }

    /// The packages to install for `index`, dependencies first, each once.
    fn plan(&self, index: usize, order: &mut Vec<usize>) {
        if self.packages[index].installed || self.queued(index).is_some() || order.contains(&index)
        {
            return;
        }
        for &need in self.packages[index].needs {
            self.plan(need, order);
        }
        order.push(index);
    }

    /// The installed packages that need `index`.
    fn needed_by(&self, index: usize) -> Vec<&'static str> {
        self.packages
            .iter()
            .filter(|p| p.installed && p.needs.contains(&index))
            .map(|p| p.name)
            .collect()
    }

    /// `ferro uninstall <name>`, refused while another package needs it.
    pub fn uninstall(&mut self, name: &str) {
        let Some(index) = self.index(name) else {
            return;
        };
        if !self.packages[index].installed || self.queued(index).is_some() {
            return;
        }
        self.say(Tone::Command, format!("ferro uninstall {name}"));
        let users = self.needed_by(index);
        if !users.is_empty() {
            self.say(
                Tone::Note,
                format!("{name} is needed by {}: kept.", users.join(", ")),
            );
            return;
        }
        self.queue.push(Task {
            package: index,
            work: Work::Remove,
            time: 0.0,
            asked: true,
        });
    }

    /// `ferro upgrade [name]`: every outdated package that is not pinned.
    pub fn upgrade(&mut self, name: Option<&str>) {
        let only = name.and_then(|n| self.index(n));
        self.say(
            Tone::Command,
            match name {
                Some(name) => format!("ferro upgrade {name}"),
                None => "ferro upgrade".to_owned(),
            },
        );
        let targets: Vec<usize> = (0..self.packages.len())
            .filter(|&i| only.is_none_or(|o| o == i))
            .filter(|&i| {
                let p = &self.packages[i];
                p.installed && p.outdated && !p.pinned && self.queued(i).is_none()
            })
            .collect();
        if targets.is_empty() {
            self.say(Tone::Note, "Everything is up to date.");
        }
        for package in targets {
            self.queue.push(Task {
                package,
                work: Work::Upgrade,
                time: 0.0,
                asked: true,
            });
        }
    }

    /// `ferro pin` and `ferro unpin`.
    pub fn pin(&mut self, name: &str, pinned: bool) {
        let Some(index) = self.index(name) else {
            return;
        };
        self.packages[index].pinned = pinned;
        let command = if pinned { "pin" } else { "unpin" };
        self.say(Tone::Command, format!("ferro {command} {name}"));
        self.say(
            Tone::Done,
            format!("{name} {}", if pinned { "pinned" } else { "unpinned" }),
        );
    }

    /// `ferro autoremove`: the dependencies nothing needs any more.
    pub fn autoremove(&mut self) {
        self.say(Tone::Command, "ferro autoremove");
        let unused: Vec<usize> = (0..self.packages.len())
            .filter(|&i| {
                let p = &self.packages[i];
                p.installed && p.as_dependency && self.needed_by(i).is_empty()
            })
            .collect();
        if unused.is_empty() {
            self.say(Tone::Note, "No unused dependency.");
        }
        for package in unused {
            if self.queued(package).is_none() {
                self.queue.push(Task {
                    package,
                    work: Work::Remove,
                    time: 0.0,
                    asked: false,
                });
            }
        }
    }

    /// `ferro cleanup`.
    pub fn cleanup(&mut self) {
        self.say(Tone::Command, "ferro cleanup");
        self.say(Tone::Done, "Old versions and stale downloads removed");
    }

    /// `ferro services start|stop|restart <name>`.
    pub fn service(&mut self, name: &str, action: &str) {
        let Some(index) = self.index(name) else {
            return;
        };
        if !self.packages[index].installed {
            return;
        }
        self.say(Tone::Command, format!("ferro services {action} {name}"));
        self.packages[index].running = action != "stop";
        let state = match action {
            "stop" => "stopped",
            "restart" => "restarted",
            _ => "started",
        };
        self.say(Tone::Done, format!("{name} {state}"));
    }

    /// `ferro doctor`.
    pub fn diagnose(&mut self) {
        self.say(Tone::Command, "ferro doctor");
        self.doctor = Some(0.0);
    }

    // ----- Time ------------------------------------------------------------------------

    /// Moves the operations forward by `dt` seconds.
    pub fn advance(&mut self, dt: f32) {
        if let Some(time) = self.doctor {
            let total = CHECKS.len() as f32 * STEP;
            if time < total {
                let next = (time + dt).min(total);
                let (before, after) = ((time / STEP) as usize, (next / STEP) as usize);
                for check in &CHECKS[before.min(CHECKS.len())..after.min(CHECKS.len())] {
                    self.say(Tone::Done, *check);
                }
                if next >= total {
                    self.say(Tone::Note, "Your system is ready to forge.");
                }
                self.doctor = Some(next);
            }
        }

        let Some(task) = self.queue.first_mut() else {
            return;
        };
        let name = self.packages[task.package].name;
        let before = task.time;
        task.time += dt;
        let task = *task;
        if task.work != Work::Remove {
            // Each step is announced when it starts.
            let steps = [
                "Resolving packages...",
                "Downloading packages...",
                "Verifying integrity...",
                "Installing packages...",
            ];
            let first = if before == 0.0 {
                0
            } else {
                (before / STEP) as usize + 1
            };
            let last = ((task.time / STEP) as usize).min(3);
            for step in steps.iter().take(last + 1).skip(first) {
                self.say(Tone::Step, format!("{step}  {name}"));
            }
        } else if before == 0.0 {
            self.say(Tone::Step, format!("Removing {name}..."));
        }
        if task.time < task.duration() {
            return;
        }
        self.queue.remove(0);
        let package = &mut self.packages[task.package];
        match task.work {
            Work::Install => {
                package.installed = true;
                package.as_dependency = !task.asked;
                self.say(Tone::Done, format!("{name} installed"));
            }
            Work::Upgrade => {
                package.outdated = false;
                self.say(Tone::Done, format!("{name} upgraded"));
            }
            Work::Remove => {
                package.installed = false;
                package.as_dependency = false;
                package.running = false;
                package.pinned = false;
                self.say(Tone::Done, format!("{name} uninstalled"));
            }
        }
    }

    // ----- The interface ---------------------------------------------------------------

    /// The look of the site, given to egui once.
    pub fn style(ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        ctx.global_style_mut(|style| {
            style.text_styles = [
                (TextStyle::Heading, FontId::proportional(20.0)),
                (TextStyle::Body, FontId::proportional(15.0)),
                (TextStyle::Button, FontId::proportional(14.5)),
                (TextStyle::Small, FontId::proportional(12.5)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ]
            .into();
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);
            style.spacing.button_padding = Vec2::new(14.0, 9.0);
            style.spacing.interact_size.y = 38.0;
            style.interaction.selectable_labels = false;

            let visuals = &mut style.visuals;
            visuals.panel_fill = INK;
            visuals.window_fill = PANEL;
            visuals.extreme_bg_color = Color32::from_rgb(15, 13, 11);
            visuals.faint_bg_color = PANEL;
            visuals.override_text_color = Some(TEXT);
            visuals.selection.bg_fill = FIRE;
            visuals.selection.stroke = Stroke::new(1.0, ON_FIRE);
            visuals.hyperlink_color = AMBER;
            let radius = CornerRadius::same(10);
            let widgets = &mut visuals.widgets;
            widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
            widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
            widgets.noninteractive.corner_radius = radius;
            widgets.inactive.bg_fill = RAISED;
            widgets.inactive.weak_bg_fill = RAISED;
            widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
            widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
            widgets.inactive.corner_radius = radius;
            widgets.hovered.bg_fill = Color32::from_rgb(58, 44, 30);
            widgets.hovered.weak_bg_fill = Color32::from_rgb(58, 44, 30);
            widgets.hovered.bg_stroke = Stroke::new(1.0, AMBER);
            widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
            widgets.hovered.corner_radius = radius;
            widgets.active.bg_fill = FIRE;
            widgets.active.weak_bg_fill = FIRE;
            widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
            widgets.active.fg_stroke = Stroke::new(1.0, ON_FIRE);
            widgets.active.corner_radius = radius;
            widgets.open = widgets.hovered;
        });
    }

    /// Draws the desk and moves the operations forward.
    pub fn ui(&mut self, ui: &mut Ui) {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.advance(dt);
        if self.is_busy() {
            ui.ctx().request_repaint();
        }

        egui::Panel::top("ferro-top")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .show(ui, |ui| self.header(ui));
        let terminal_height = (ui.available_height() * 0.32).clamp(120.0, 230.0);
        egui::Panel::bottom("ferro-terminal")
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(15, 13, 11))
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .exact_size(terminal_height)
            .show(ui, |ui| self.terminal(ui));
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(INK)
                    .inner_margin(Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt(self.tab as u8)
                    .auto_shrink(false)
                    .show(ui, |ui| match self.tab {
                        Tab::Catalog => self.catalog(ui),
                        Tab::Installed => self.installed(ui),
                        Tab::Services => self.services(ui),
                        Tab::Doctor => self.doctor(ui),
                    });
            });
    }

    fn header(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let count = self.packages.iter().filter(|p| p.installed).count();
            for (index, tab) in [Tab::Catalog, Tab::Installed, Tab::Services, Tab::Doctor]
                .into_iter()
                .enumerate()
            {
                let selected = self.tab == tab;
                let label = if tab == Tab::Installed {
                    format!("{} · {count}", t.tabs[index])
                } else {
                    t.tabs[index].to_owned()
                };
                let text =
                    RichText::new(label)
                        .strong()
                        .color(if selected { ON_FIRE } else { MUTED });
                let button = Button::new(text)
                    .fill(if selected { FIRE } else { RAISED })
                    .corner_radius(CornerRadius::same(255));
                if ui.add(button).clicked() {
                    self.tab = tab;
                }
            }
        });
        ui.label(RichText::new(t.simulation).small().color(DIM));
    }

    /// A card around the row of a package.
    fn card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add_contents(ui);
            });
    }

    fn accent(text: &str) -> Button<'static> {
        Button::new(RichText::new(text.to_owned()).strong().color(ON_FIRE)).fill(FIRE)
    }

    fn name(ui: &mut Ui, name: &str) {
        ui.label(
            RichText::new(name)
                .monospace()
                .size(15.0)
                .strong()
                .color(GOLD),
        );
    }

    /// The progress of the task of a package, when it has one.
    fn progress(&self, ui: &mut Ui, index: usize) -> bool {
        let t = self.t();
        let Some(task) = self.queued(index) else {
            return false;
        };
        let active = self
            .queue
            .first()
            .is_some_and(|first| first.package == index);
        if !active {
            ui.label(RichText::new(t.queued).small().color(DIM));
            return true;
        }
        let label = match task.work {
            Work::Remove => t.removing,
            _ => t.steps[task.step()],
        };
        ui.add(
            ProgressBar::new((task.time / task.duration()).clamp(0.0, 1.0))
                .fill(FIRE)
                .desired_height(22.0)
                .corner_radius(CornerRadius::same(8))
                .text(RichText::new(label).small().strong().color(TEXT)),
        );
        true
    }

    fn catalog(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.add(
            TextEdit::singleline(&mut self.query)
                .hint_text(t.search)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(12, 10)),
        );
        let query = self.query.trim().to_lowercase();
        let found: Vec<usize> = (0..self.packages.len())
            .filter(|&i| {
                query.is_empty()
                    || self.packages[i].name.contains(&query)
                    || t.packages[i].to_lowercase().contains(&query)
            })
            .collect();
        if found.is_empty() {
            ui.label(RichText::new(t.nothing_found).color(MUTED));
        }
        for index in found {
            let (name, installed) = (self.packages[index].name, self.packages[index].installed);
            let needs: Vec<&str> = self.packages[index]
                .needs
                .iter()
                .map(|&n| self.packages[n].name)
                .collect();
            let mut clicked = false;
            Self::card(ui, |ui| {
                egui::Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            Self::name(ui, name);
                            ui.label(RichText::new(t.packages[index]).color(MUTED));
                            if !needs.is_empty() {
                                ui.label(
                                    RichText::new(format!("{} {}", t.needs, needs.join(", ")))
                                        .small()
                                        .color(DIM),
                                );
                            }
                        });
                    },
                    |ui| {
                        if self.queued(index).is_some() {
                            return;
                        }
                        if installed {
                            ui.label(RichText::new(format!("✔ {}", t.installed)).color(OK));
                        } else if ui.add(Self::accent(t.install)).clicked() {
                            clicked = true;
                        }
                    },
                );
                self.progress(ui, index);
            });
            if clicked {
                self.install(name);
            }
        }
    }

    fn installed(&mut self, ui: &mut Ui) {
        let t = self.t();
        let mut action: Option<(&'static str, &'static str)> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.add(Self::accent(t.upgrade_all)).clicked() {
                action = Some(("upgrade", ""));
            }
            if ui.button(t.autoremove).clicked() {
                action = Some(("autoremove", ""));
            }
            if ui.button(t.cleanup).clicked() {
                action = Some(("cleanup", ""));
            }
        });
        let installed: Vec<usize> = (0..self.packages.len())
            .filter(|&i| self.packages[i].installed)
            .collect();
        if installed.is_empty() {
            ui.label(RichText::new(t.nothing_installed).color(MUTED));
        }
        for index in installed {
            let p = &self.packages[index];
            let (name, outdated, pinned, dependency) =
                (p.name, p.outdated, p.pinned, p.as_dependency);
            Self::card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    Self::name(ui, name);
                    if dependency {
                        ui.label(RichText::new(t.dependency).small().color(DIM));
                    }
                    if outdated {
                        ui.label(RichText::new(t.outdated).small().color(AMBER));
                    } else {
                        ui.label(RichText::new(t.up_to_date).small().color(OK));
                    }
                });
                if self.progress(ui, index) {
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if outdated && !pinned && ui.add(Self::accent(t.upgrade)).clicked() {
                        action = Some(("upgrade", name));
                    }
                    let label = if pinned { t.pinned } else { t.pin };
                    if ui.add(Button::new(label).selected(pinned)).clicked() {
                        action = Some((if pinned { "unpin" } else { "pin" }, name));
                    }
                    if ui.button(t.remove).clicked() {
                        action = Some(("uninstall", name));
                    }
                });
            });
        }
        match action {
            Some(("upgrade", "")) => self.upgrade(None),
            Some(("upgrade", name)) => self.upgrade(Some(name)),
            Some(("autoremove", _)) => self.autoremove(),
            Some(("cleanup", _)) => self.cleanup(),
            Some(("pin", name)) => self.pin(name, true),
            Some(("unpin", name)) => self.pin(name, false),
            Some(("uninstall", name)) => self.uninstall(name),
            _ => {}
        }
    }

    fn services(&mut self, ui: &mut Ui) {
        let t = self.t();
        let services: Vec<usize> = (0..self.packages.len())
            .filter(|&i| self.packages[i].service)
            .collect();
        let mut action: Option<(&'static str, &'static str)> = None;
        for index in services {
            let p = &self.packages[index];
            let (name, installed, running) = (p.name, p.installed, p.running);
            Self::card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let color = if running { OK } else { DIM };
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 5.0, color);
                    if running {
                        // A halo that breathes while the service runs.
                        let pulse = (ui.input(|i| i.time) * 3.0).sin() as f32 * 0.5 + 0.5;
                        ui.painter().circle_stroke(
                            rect.center(),
                            6.0 + pulse * 3.0,
                            Stroke::new(1.0, OK.gamma_multiply(0.6 - pulse * 0.5)),
                        );
                        ui.ctx().request_repaint();
                    }
                    Self::name(ui, name);
                    let state = if running { t.running } else { t.stopped };
                    ui.label(RichText::new(state).small().color(color));
                });
                if self.progress(ui, index) {
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if !installed {
                        if ui.add(Self::accent(t.install)).clicked() {
                            action = Some(("install", name));
                        }
                    } else if running {
                        if ui.button(t.stop).clicked() {
                            action = Some(("stop", name));
                        }
                        if ui.button(t.restart).clicked() {
                            action = Some(("restart", name));
                        }
                    } else if ui.add(Self::accent(t.start)).clicked() {
                        action = Some(("start", name));
                    }
                });
            });
        }
        ui.label(RichText::new(t.services_hint).small().color(DIM));
        match action {
            Some(("install", name)) => self.install(name),
            Some((verb, name)) => self.service(name, verb),
            None => {}
        }
    }

    fn doctor(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.label(RichText::new(t.doctor_hint).color(MUTED));
        let running = self.doctor.is_some_and(|d| d < CHECKS.len() as f32 * STEP);
        if ui
            .add_enabled(!running, Self::accent(t.doctor_run))
            .clicked()
        {
            self.diagnose();
        }
        let Some(time) = self.doctor else { return };
        Self::card(ui, |ui| {
            for (index, check) in CHECKS.iter().enumerate() {
                let done = time >= (index + 1) as f32 * STEP;
                let started = time >= index as f32 * STEP;
                ui.horizontal(|ui| {
                    if done {
                        ui.label(RichText::new("✔").color(OK));
                    } else if started {
                        ui.add(egui::Spinner::new().size(14.0).color(AMBER));
                    } else {
                        ui.label(RichText::new("·").color(DIM));
                    }
                    ui.label(RichText::new(*check).monospace().color(if done {
                        TEXT
                    } else {
                        DIM
                    }));
                });
            }
            if !running {
                ui.add_space(4.0);
                ui.label(RichText::new(t.doctor_ready).strong().color(GOLD));
            }
        });
    }

    fn terminal(&mut self, ui: &mut Ui) {
        let t = self.t();
        let mut clear = false;
        egui::Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(t.terminal).small().strong().color(AMBER));
                    ui.label(RichText::new(t.terminal_hint).small().color(DIM));
                });
            },
            |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clear = ui.add(Button::new(t.clear).small()).clicked();
                });
            },
        );
        if clear {
            self.log.clear();
        }
        ScrollArea::vertical()
            .id_salt("ferro-log")
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (tone, line) in &self.log {
                    let text = match tone {
                        Tone::Command => RichText::new(format!("$ {line}")).color(TEXT).strong(),
                        Tone::Step => RichText::new(format!("  {line}")).color(MUTED),
                        Tone::Done => RichText::new(format!("✔ {line}")).color(OK),
                        Tone::Note => RichText::new(line).color(DIM),
                    };
                    ui.label(text.monospace());
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lets every pending operation finish.
    fn settle(desk: &mut Desk) {
        for _ in 0..400 {
            desk.advance(0.05);
        }
        assert!(!desk.is_busy());
    }

    fn lines(desk: &Desk) -> Vec<&str> {
        desk.log().iter().map(|(_, line)| line.as_str()).collect()
    }

    #[test]
    fn installing_a_package_installs_its_dependencies_first() {
        let mut desk = Desk::new(Lang::En);
        assert!(!desk.is_installed("ripgrep") && !desk.is_installed("pcre2"));
        desk.install("ripgrep");
        assert!(desk.is_busy());
        settle(&mut desk);
        assert!(desk.is_installed("ripgrep") && desk.is_installed("pcre2"));
        let log = lines(&desk);
        let at = |line: &str| log.iter().position(|l| *l == line).unwrap();
        assert!(at("ferro install ripgrep") < at("pcre2 installed"));
        assert!(at("pcre2 installed") < at("ripgrep installed"));
        // Asking again does nothing.
        let before = desk.log().len();
        desk.install("ripgrep");
        assert_eq!(desk.log().len(), before);
    }

    #[test]
    fn a_dependency_is_kept_while_it_is_needed_then_removed_as_unused() {
        let mut desk = Desk::new(Lang::Fr);
        desk.install("ripgrep");
        settle(&mut desk);
        desk.uninstall("pcre2");
        settle(&mut desk);
        assert!(desk.is_installed("pcre2"), "ripgrep still needs it");
        desk.uninstall("ripgrep");
        settle(&mut desk);
        assert!(!desk.is_installed("ripgrep") && desk.is_installed("pcre2"));
        desk.autoremove();
        settle(&mut desk);
        assert!(!desk.is_installed("pcre2"));
        // openssl is still needed by node.
        assert!(desk.is_installed("openssl"));
    }

    #[test]
    fn upgrades_skip_pinned_packages() {
        let mut desk = Desk::new(Lang::Es);
        desk.pin("node", true);
        desk.upgrade(None);
        settle(&mut desk);
        assert!(lines(&desk).contains(&"Everything is up to date."));
        desk.pin("node", false);
        desk.upgrade(Some("node"));
        settle(&mut desk);
        assert!(lines(&desk).contains(&"node upgraded"));
    }

    #[test]
    fn services_and_the_doctor_write_their_commands() {
        let mut desk = Desk::new(Lang::En);
        desk.service("redis", "start");
        assert!(
            !lines(&desk).contains(&"ferro services start redis"),
            "not installed"
        );
        desk.install("redis");
        settle(&mut desk);
        desk.service("redis", "start");
        desk.diagnose();
        settle(&mut desk);
        let log = lines(&desk);
        for line in [
            "ferro services start redis",
            "redis started",
            "ferro doctor",
            "Repositories are reachable",
            "Your system is ready to forge.",
        ] {
            assert!(log.contains(&line), "{line}");
        }
    }

    /// The whole interface is drawn, in each language and on each tab, on a phone.
    #[test]
    fn the_interface_draws_on_a_small_screen() {
        for lang in Lang::ALL {
            let ctx = egui::Context::default();
            Desk::style(&ctx);
            let mut desk = Desk::new(lang);
            desk.install("nginx");
            desk.diagnose();
            for tab in [Tab::Catalog, Tab::Installed, Tab::Services, Tab::Doctor] {
                desk.tab = tab;
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(320.0, 560.0),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| desk.ui(ui));
                    assert!(!output.shapes.is_empty(), "{lang:?} {tab:?}");
                    // No renderer here: the font texture is not uploaded anywhere.
                    output.textures_delta.clear();
                }
            }
        }
    }
}
