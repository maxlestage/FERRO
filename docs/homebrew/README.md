# The packages of Homebrew

FERRO installs the packages Homebrew publishes, with all they need, and can take over
from a Homebrew that is already there. It runs neither Homebrew nor Ruby.

```sh
ferro install wget              # not in FERRO's own registry: Homebrew's
ferro install homebrew/jq       # Homebrew's jq, although FERRO has one
ferro install font-fira-code    # its fonts and applications too (its "casks")
ferro upgrade                   # everything, of every kind
ferro brew status               # what FERRO finds of Homebrew here, and what it does with it
ferro brew bundle               # what a Brewfile lists
ferro brew retire               # put Homebrew itself aside: `brew` then calls FERRO
ferro brew restore              # … and put it back
```

## Which package a name is

FERRO's own registries come first, then Homebrew's catalog. `homebrew/<name>` always
means Homebrew's. `python@3.14` is FERRO's `python3.14`, for each line that has its package; but
Homebrew's own once it is installed in a Homebrew FERRO takes care of. `uninstall`, `rollback`, `why`
and `quarantine` take it for FERRO's only if Homebrew's was never here, installed or in the history:
otherwise they ask for `python3.14` or `homebrew/python@3.14`. Two names
that are Homebrew's own stay so, though FERRO has the program under another: `python3` (FERRO's is
`python`) and `java` (`openjdk`). Once FERRO takes care of a Homebrew, what it installed stays its own:
`ferro install jq` then says it is there, and `ferro upgrade jq` upgrades that one. Until
then that Homebrew is left alone: `ferro install jq` installs FERRO's. What a package of Homebrew needs is always taken from
Homebrew.

The general commands are about both kinds: `install`, `uninstall`, `list`, `info`,
`search`, `outdated`, `upgrade`, `pin`, `unpin`, `pins`, `autoremove`, `cleanup --all`,
`update`, `why`, `versions`, `switch`, `services`, `verify`. With `--json`, lists hold
both (`"source": "homebrew"` marks Homebrew's), and the other answers have a
`homebrew` key.

What Homebrew deprecates, disables or no longer publishes is told before an installation and
after it: see [when a package is on its way
out](../commands/README.md#when-a-package-is-on-its-way-out).

`ferro brew …` is about Homebrew's packages alone, with the words of `brew`: `install`,
`reinstall`, `upgrade`, `uninstall`, `list`, `leaves`, `info`, `search`, `outdated`,
`desc`, `home`, `deps` (`--tree`, `--installed`), `uses`, `missing`, `linkage`,
`fetch` (`--deps`), `which-formula`, `formulae`, `casks`, `commands`, `alias`, `unalias`, `exec`, `tab`, `autoremove`,
`cleanup`, `switch`, `pin`, `unpin`, `link`, `unlink`, `postinstall`, `services`, `bundle`,
`tap`, `untap`, `shellenv`, `--prefix`, `--cellar`, `--caskroom`, `--cache`, `--repository`,
`--taps`, `--version`. `info` and `outdated` also print Homebrew's own JSON (`--json=v1`,
`--json=v2`), for the scripts that read it. `--cache` followed by names says where the
download of each is kept, once it is there.

Without `brew`, they are not commands of `ferro`, but for `remove`, `rm` and `ls`: it answers with
the line to type, options included (`ferro deps jq`: `ferro brew deps jq`; `ferro install --cask zed`:
`ferro brew install --cask zed`).

`fetch` downloads packages and applications, checks them and keeps them in the cache, for an
installation without a network; nothing is downloaded when one of those asked for cannot be
installed here, or is refused by the policy. An application whose vendor's file has no SHA-256
in the catalog cannot be checked: it is refused. `ferro cleanup` removes what was fetched and
not installed.

A name that the catalog does not have is answered with what you may have meant: the versions
there are (`node@18`: `node`, `node@24`…), the package that has a command of this name
(`cargo`: `rust`), or the closest spelling (`riprep`: `ripgrep`). A search that finds nothing says
the latter, and a name that is not installed is looked for in the same way among what is
(`ferro uninstall npm`: a command of `node@22`). When one of several packages
cannot be installed, none is: FERRO names all those that cannot, with the reason of each, and
gives the command for the rest.

```console
$ ferro brew install wget duti jq mlx-lm
error: duti cannot be installed: it is for another system or processor
These cannot be installed either:
  mlx-lm cannot be installed, because of mlx, which it needs: it is for another system or processor
The rest can be installed: `ferro brew install wget jq`
```

Several versions of one tool may be installed together (`ferro brew install llvm@21 llvm`): the
commands are those of the one without a number, and `ferro brew link llvm@21` gives them to
another, as `brew link` does. When files that are of no package keep the commands of one out of
the prefix, FERRO leaves them and says so: `ferro brew link --overwrite <package>` replaces
them. They are not lost: they go to `var/homebrew/ferro-replaced/` of the prefix, and FERRO says
where. `--force` does something else, as in Homebrew: it links a package that is not linked by
default. One that would hide what macOS has is not linked at all, in the place where Homebrew
installs: FERRO says what to add to your `PATH`.

The commands that Homebrew has for those who write it and its formulas (`create`, `edit`,
`audit`, `bump`…) are not here.
Each says so, with what to use instead when there is something.

## Where they go

FERRO works in a prefix laid out exactly as Homebrew's: `Cellar`, `opt`, the links in
`bin`, `lib` and `share`, and the same receipt in each package. What is on the disk is
the only truth: FERRO keeps no list of its own, so that Homebrew and FERRO can work on
the same packages, one after the other.

The prefix is, in this order:

1. the one `homebrew.prefix` names (`ferro config set homebrew.prefix /opt/homebrew`);
2. FERRO's own directory, if packages or applications of Homebrew are in it already;
3. the Homebrew of this machine, if it is made for this processor and this user can
   write in it;
4. the place Homebrew uses by default, if `ferro brew setup` prepared it;
5. FERRO's own directory, `~/.ferro`.

Most packages work anywhere. Some have their path written in their programs and work
only in the default place (`/opt/homebrew`, `/usr/local` or
`/home/linuxbrew/.linuxbrew`), or in a prefix whose path is short enough. FERRO says so
instead of installing a program that would not start. They are many: on a Mac with Apple
silicon, 3,785 of the 8,806 packages work only in `/opt/homebrew`, or need one that does (27
December 2026). Of the 200 most asked for they are 97, 16 of which FERRO has in its own registry too
(`node`, `python`, `tmux`…); `git`, `wget` and `ffmpeg` are among the others.
Homebrew is preparing packages built under a longer path, which leaves more room; FERRO puts the
path of your prefix in these too.
`ferro brew setup` prepares the
default place: it shows the one command that needs `sudo`, runs it if you accept, and
moves the packages there, each from its own source, with the commands and the records of the
applications. The services stop (`ferro brew services start` starts them again from there), and what the packages keep (a database in `var`, the settings that
you changed in `etc`) stays in FERRO's directory: it names them before it does anything, and asks.
Stopped before the end, it loses nothing: until all is there, FERRO goes on with what it has, and
`ferro brew setup` again does what is left. What was linked stays linked, and what was not stays
so; a pinned package keeps its version, and when it cannot, FERRO says so and stops there.
An installation that needs it proposes it, in a terminal, and goes on
once it is accepted; without a terminal, or with `--yes`, it says so and changes nothing. A
`Brewfile` leaves out what cannot be installed yet, and says it. Packages that are in another
prefix that you chose do not move: `setup` refuses, rather than leave them there without a word.

`eval "$(ferro brew shellenv)"`, in the file of your shell, puts the commands on the
`PATH`. When another program of the same name comes before one of them (`/usr/bin/git`, or the
`node` of `node` for that of `node@24`), the installation and `ferro info` say which one runs, and
how to have the other.

A command of FERRO's own registry keeps its name: if FERRO's `jq` is installed,
Homebrew's `jq` is reached through `opt/jq/bin/jq`.

## Applications and fonts

Homebrew's *casks* are what vendors publish themselves: applications for macOS, fonts,
commands. FERRO installs them where Homebrew does (`/Applications`, `~/Library/Fonts`; on
Linux `~/.local/share/fonts`), with the same records in the `Caskroom`, so that either can
go on from the other. `ferro install`, `upgrade`, `uninstall`, `list`, `info`, `search`
and `outdated` are about them too. A name that is both a package and an application is the
package; `--cask` and `--formula`, in `ferro brew …`, choose.

| Option of `ferro brew` | Effect |
|---|---|
| `--cask`, `--formula` | Only the applications, only the packages |
| `install --adopt` | Take over an application already there, when it is the same |
| `install --force`, and `reinstall`, `upgrade` | Install an application though its place is taken: what is there goes to `var/homebrew/ferro-replaced/` of the prefix, and FERRO says where. What only an administrator can change stays, and the application is refused |
| `install --overwrite`, and `reinstall`, `upgrade` | Link a package though files of yours are in the way: they go to the same place |
| `install --appdir <directory>` | Put applications there; kept from one version to the next (`HOMEBREW_CASK_OPTS` is read) |
| `install --fontdir`, `--prefpanedir`, `--qlplugindir`, `--servicedir`… | The same for the rest of what an application brings: `ferro brew install --help` names them all |
| `install --language <languages>` | The language of an application that its vendor publishes in several: `fr`, `pt-BR`, or `de,fr` for the first that it has. Kept from one version to the next; without it, that of your Mac |
| `install --no-binaries`, and `reinstall`, `upgrade` | An application without the commands it has for the terminal. Said once for all with `HOMEBREW_CASK_OPTS=--no-binaries`, which `--binaries` sets aside; the last of them wins, and quotes are read as in a shell |
| `install --skip-post-install` | Leaves what finishes the installation of these packages for later, in an image for instance: `ferro brew postinstall` does it |
| `upgrade --greedy`, `outdated --greedy` | Also those that update themselves, unless they are at that version or a later one already, and those without a version. Without it, one that updates itself is upgraded when the one on your Mac is older for sure: it did not do it. `info` says which version it brought itself to |
| `uninstall --zap` | Also what the application left behind, as its catalog says: what it wrote for you goes to the trash, and its services, its packages of macOS and the files only an administrator removes go too. What that runs is shown and accepted with the rest |
| `install --yes`, `upgrade` and `reinstall --yes`, `uninstall --yes` | Accept what the applications run, the programs of their vendors and what only an administrator can do: it is shown, and not asked |

- **Checked.** What is downloaded must have the SHA-256 of the signed catalog. Many
  vendors publish no fixed file, and the catalog then has no digest: FERRO says so before
  it installs. `security.require_signatures = true` refuses them.
- **Asked once.** macOS asks before it opens for the first time an application that comes
  from the Internet. A new version does not ask again when its signature fulfills what the
  one of the older version requires, which means the same author; else FERRO says that it
  will.
- **Nothing half done.** Files are put in place through the journal used for packages: a
  failure puts the previous version back.
- **Asked first: what an application runs.** The installer of its vendor (`.pkg`, or a
  program), a program that finishes the installation (Google Cloud CLI, OrbStack,
  Parallels), and what only an administrator can do: to give files to their user (macFUSE,
  VirtualBox), or to put something in `/Library`, for all the users of the Mac (audio drivers,
  keyboard layouts, JDKs, KiCad), there because of its catalog or of a directory you chose, or
  a link where only an administrator writes (Docker, in `/usr/local/bin`). FERRO shows the
  commands as they are run, with the real paths, before anything is installed, and asks:

  ```text
  To install orbstack, FERRO runs:
      /Applications/OrbStack.app/Contents/MacOS/bin/orbctl _internal brew-postflight
  FERRO does not see what the program of a vendor does, and cannot undo it.
  Go on? [y/N]
  ```

  Nothing goes through a shell: what the catalog gives is passed as it is. What would not be
  seen in a terminal, or would change what is read there, is written as a shell does
  (`$'a\x1bb'`). What follows a `#` is not part of the command: when it is run, or what it
  says with too many words. `--dry-run` shows the same, asks nothing, and `--json` has it in `runs`. Without
  a terminal, FERRO refuses unless `--yes` is given; the links alone do not make it refuse:
  they are left for you to type.
- **What takes it away too.** An upgrade or a reinstallation first removes the version that is
  there: what that runs (the programs of its vendor, what only an administrator removes) is
  shown and accepted with the rest, in the same question. `uninstall` shows the same, for all
  that you named, before anything goes, and asks once; `--yes` accepts it, and `--json` has it
  in `runs`, once it is done. With nobody to ask and without `--yes`, nothing changed: an
  application that a program of its own removes, or that only an administrator can remove, is
  refused before anything is touched, and what else takes the administrator is left for you to
  type.
- **What is run is what was accepted.** FERRO looks again just before each application is put
  in place or removed. If something else than what you accepted is to be run, because the
  catalog or this Mac changed in the meantime, it asks again, or stops there and changes
  nothing of this application; with several to remove, all are looked at before the first one
  goes. Files that are gone since by themselves change nothing to what you accepted.
- **With several applications.** With several names, FERRO's own packages among them or not, it asks before it installs any:
  refused, nothing is installed. In an upgrade the applications stay as they are, and the
  packages are upgraded.
- **One that fails keeps none of the others back.** In an upgrade, or when several are removed,
  FERRO goes on with the others, then says which failed and why, and ends with an error. One
  that needs another that failed is left as it is.
- **Renamed by Homebrew.** An application that has another name now takes it at its next upgrade,
  or with `ferro brew migrate`; the former name still leads to it.
- **Stopped while an administrator's commands run**, once the application is gone: the next
  command says which of them are still to be typed.
- **What is there belongs to the administrator**: the application itself, what it put in
  `/Library`, or a directory that its older version has to delete, where the new one goes.
  FERRO sees it before it installs or removes anything: without a terminal nor `--yes`, it
  refuses then, and says so.
- **When it fails at the end.** A program that finishes the installation and fails makes all
  of it fail, as with Homebrew: the application is taken away again, or the older version put
  back, and what the program said is shown. What was given to somebody goes back to its owner
  of before. What the program did itself stays. So does what was removed of the older version
  before the installer of the new one ran: its files for all the users, and what its `uninstall`
  puts in the trash. FERRO then says what is not as it was.
- **In `/Library`**, only what the application brings is put, and nothing that is there
  already is replaced. Its removal takes that away, and leaves the directory it was in.
- **Unlike Homebrew**, which runs some of these programs in a sandbox of macOS, FERRO runs
  them as you would in a terminal: they can do all you can. If FERRO is killed after the
  administrator moved something, the next command cannot put it back alone: it says what is
  left, and the command to type.
- **Not installed**, with the reason: what only instructions in Ruby could install, what
  needs a form to be filled in, what writes elsewhere (`/etc`), and a step that FERRO does not
  know. In `/tmp`, only the empty file by which a cask tells its installer to ask nothing is made.
- **How many that is.** On 30 December 2026, on macOS 26 with Apple silicon, 7,108 of the 7,986
  applications of Homebrew can be installed. It disabled 849 of the others itself, 26 are for
  another system, and the vendors of 3 want a form filled in. No package is refused that Homebrew
  would install there. Of those that are there already, whoever installed them, all 7,986 can be
  removed, with what they leave (`--zap`).
- **Refused with what it brings.** When everything is upgraded, an application that is
  refused does not keep the others back, and the packages and applications that only it
  needs are not installed.

## Taking over from Homebrew

Nothing has to be installed again. On a machine that has a Homebrew, `ferro brew
status` shows its packages, those that have another name now, and those FERRO leaves as
they are, with the reason. From the first `ferro brew install` or `upgrade`, `ferro
list` and `ferro upgrade` include them.

`ferro brew retire` puts Homebrew's own code aside, in one directory of the prefix. The
packages do not move. The `brew` command stays and calls FERRO, so that scripts go on, and Tab
still completes its words in bash, zsh and fish, where Homebrew had put its own completions.
Before that, FERRO says what it knows would stop working, and names each package and each
application that nobody will update any more, with its version and the reason: what comes
from another source than Homebrew's own, what was compiled here or installed from a file,
what Homebrew no longer publishes (`not_updated` in the JSON). `ferro brew restore` puts
everything back.

`ferro brew bundle` reads a `Brewfile`: `install` (the default), `upgrade`, `check` (exit code 1
when something is missing), `dump` and `list`; it [changes one](#a-brewfile) with `add`, `remove`
and `edit`, removes what it does not list with `cleanup`, and runs a command with what it lists
with `exec`, `sh` and `env`; `--file` (`-` for the standard input), `--global`, `--no-upgrade`.
FERRO reads the files that are lists, conditions on the system included. It refuses,
with the line, a file that is a program. A command the file wants run (`postinstall:`)
is shown first and run only if you accept it, or with `--yes`; with `--json`, it is shown on
standard error as `{"command": "…"}`. All that is to be accepted is asked before anything is
installed, once: [what each application runs](#applications-and-fonts), for those that run
something, then these commands. An application that is refused is left out, with its command and
the applications that need it, and the rest is installed: it is then told with what is left to
you, and the exit code is 1.

### A Brewfile

```sh
ferro brew bundle add wget              # with a comment above that says what it is
ferro brew bundle add --cask zed        # or --tap, --vscode, --go, --cargo, --uv, --npm…
ferro brew bundle remove wget           # its line, and this comment
ferro brew bundle cleanup               # what is here and not in the file: asks first
ferro brew bundle --cleanup             # installs, then does the same
ferro brew bundle exec -- make          # finds what the file lists before anything else
eval "$(ferro brew bundle env)"         # the same in this shell
```

- **`args:` holds for what is not there yet**, as for Homebrew. `force`, `overwrite` and the like
  change nothing to a compiled package; one to be compiled (`HEAD`, `build-from-source`) is left to
  you.
- **What a line says of a package is done, and checked**: `link: true`, `false` or `:overwrite`,
  `pin: true`, its service, its `version_file:`, written where the command runs. Without `link:`,
  a package is linked, unless it is one that is not by default: that one stays as you left it.
  `pin: true` holds the version that is there, and does not upgrade it first. With `link: false`, a
  package is installed beside those it conflicts with. What cannot be done is said, does not keep
  the rest back, and the exit code is 1.
- **An application takes its `args:` too**: its places, `language`, `require_sha: true` (not without
  a digest), `no_binaries: true` and `force: true`. One that is there already, and the same, is
  taken over, as with `--adopt`. `postinstall:` is only run for what was just installed or upgraded.
- **`add` and `remove` leave the rest of the file as you wrote it.** A package or an application
  that Homebrew does not have is not added. An entry that shares its line with something else is
  left to you. `remove` takes the entries of all kinds with this name, unless `--formula`,
  `--cask`, `--tap`… says which, and those for another system too.
- **`cleanup` keeps what the file lists and all that needs**: the packages of an application,
  and Go, Rust or Node when it lists `go`, `cargo` or `npm` entries. It also keeps a package
  whose `.keepme` says that something needs it. It shows what would go and asks; without a
  terminal it removes nothing and the exit code is 1, unless `--force` or `--yes` is given. What
  an application runs when it is removed is accepted apart, or with `--yes`. The sources, and
  what other programs installed (App Store, extensions, npm…), are never touched. What the file
  lists counts as asked for from then on: `autoremove` does not take it.
- **`exec`, `sh` and `env`** put the commands of the packages listed first on the `PATH`, and
  give compilers the headers and the libraries of those that are not linked (`CPPFLAGS`,
  `LDFLAGS`, `PKG_CONFIG_PATH`, `CMAKE_PREFIX_PATH`). `--check` runs nothing unless all that is
  listed is there; `--no-secrets` leaves out the variables that look like secrets. The rest of
  your `PATH` follows: unlike Homebrew's, this environment does not hide what is not listed.
- **What comes from other sources** (`someone/tools/app`) and is installed already is there for
  `check` and `install` too. What is missing is installed from there, under
  [the same conditions](#what-comes-from-another-source) as by its name. A name Homebrew does not
  have comes with what it may stand for, as for [an installation](#which-package-a-name-is).
- **What other programs install** (`mas`, `vscode`, `go`, `npm`, `cargo`, `uv`, `krew`, `flatpak`)
  is installed by them, once the packages are there. FERRO shows each command and runs it without
  asking: the line of the file is what asks for it. When Go, Rust, Node, `uv`, `mas` or `krew` is
  missing, its package is installed too; an editor or `flatpak` that is missing is left to you.
  What is there already is left as it is, unless with `upgrade` or `--upgrade`. As with Homebrew,
  a package of `npm` is at least one day old and runs no script of its own. A command that fails
  is told at the end, the others go on, and the exit code is 1.
- **One file for several machines**: what is only for another system (`mas` and most applications
  on Linux, `flatpak` on macOS, `winget` on both) is left out, and is not missing.
- **`dump`** says above each what it is, and which sources you trust (`brew trust`), as Homebrew
  does, then what other programs installed. When one of these does not say what it has, nothing is
  written: `--no-cargo`, for instance, leaves it out. `--no-describe`, `--no-restart`, `--formula`,
  `--cask`, `--tap`, `--npm`… and `--no-…` say what it writes.
- The variables of Homebrew count: `HOMEBREW_BUNDLE_FILE`, `HOMEBREW_BUNDLE_FILE_GLOBAL`,
  `HOMEBREW_BUNDLE_NO_UPGRADE`, `HOMEBREW_BUNDLE_BREW_SKIP` (and `CASK`, `TAP`, `MAS`, `NPM`…),
  `HOMEBREW_BUNDLE_CLEANUP_NO_BREW` (and `CASK`), `HOMEBREW_BUNDLE_DUMP_NO_BREW` (and `CASK`,
  `TAP`, `NPM`…), `HOMEBREW_BUNDLE_NO_DESCRIBE`, `HOMEBREW_BUNDLE_CHECK`.

### Your own words for `brew`

```sh
ferro brew alias up2='upgrade --greedy'   # then `brew up2`, or `ferro brew up2`
ferro brew alias big='!du -sh'            # `!`: another program than `brew`
ferro brew alias                          # those there are (`--edit`: in your editor)
ferro brew unalias up2 big
```

- Those you have already go on working. They are kept where Homebrew keeps them
  (`~/.config/brew-aliases` or `~/.brew-aliases`), in the same form: Homebrew finds yours again
  if it comes back.
- A program `brew-<name>` of your `PATH` is run by `brew <name>` too, told where the packages are
  (`HOMEBREW_PREFIX`, `HOMEBREW_CELLAR`, `HOMEBREW_REPOSITORY`, `HOMEBREW_CACHE`).
  `ferro brew commands` lists them.
- A command that `brew` has cannot be replaced. Those that come from another source, in Ruby
  (`brew cu`), are not run.

### Programs that call `brew`

Once `brew` is FERRO, Ansible (`community.general.homebrew`, `homebrew_cask`, `homebrew_tap`,
`homebrew_services`), Salt, Chef, Puppet, pyinfra, topgrade, Raycast, nix-darwin, oh-my-zsh,
ruby-build and python-build go on, and so do Cork, Applite and WailBrew, which show Homebrew in
windows. They read what `brew` prints, so that FERRO has its words under this name:

- an installation is told by `==> Fetching downloads for: …`, `==> Downloading …`, `==> Pouring …`
  (`==> Installing Cask …` or `==> Upgrading …` for an application), and `… was successfully
  installed!`. On a terminal, `Downloading 12.3MB/45MB` says where it is;
- errors begin with `Error:` and warnings with `Warning:`. A package that others need is refused
  with who needs it (`because it is required by glib, which is currently installed`), and a
  command that `brew` does not have is an `Unknown command`;
- `uninstall` also removes what came with a package and that nothing needs any more, unless
  `HOMEBREW_NO_AUTOREMOVE` is set; `ferro uninstall` leaves it, and says so;
- `cleanup` says what it frees, `autoremove` what goes, `services` the label of what it starts or
  stops, and `doctor` only what is to be looked at, or `Your system is ready to brew.`;
- `brew home`, `brew source` and `brew docs` open the page (with `HOMEBREW_BROWSER`, else
  `BROWSER`, else the browser of the system), where `ferro brew` only writes its address. `brew
  command <name>` answers with the program, or `Unknown command`, for the scripts that ask before
  they use one. `brew migrate` gives a renamed package its new name, `brew update-reset` takes the
  catalog again, and `brew options` has nothing to say of packages that are compiled already;
- `brew doctor` fails as soon as there is something to look at, `--json` has the form of Homebrew's
  (`{"tier", "findings"}`), and `--list-checks` gives the checks of FERRO, which can be named. The
  names of Homebrew are understood for those that look at the same thing (`check_missing_deps`,
  `check_for_broken_symlinks`, `check_for_unlinked_but_not_keg_only`, `check_deprecated_disabled`,
  `check_user_path_1`);

- when nothing changes, `brew update` prints `Already up-to-date.`, and `brew upgrade` and
  `install` print nothing on the standard output: they say it on the standard error;
- `brew --repository <user>/<name>` is where a source would be, also when it is not here;
- `brew tap-info` (with `--json=v1`, `--installed`) says which sources are here. `brew tap <name>
  [address]` [adds one](#add-a-source), without a copy of it, and `brew untap <name>` takes it
  away. FERRO runs nothing of the other sources, so `brew trust` lists none, and `brew untrust`
  has nothing to take back;
- `brew services info <package> --json` answers also for a package that never runs in the
  background, and errors are plain text, even with `--json`;
- `brew install`, `reinstall` and `upgrade` with `--dry-run` say what they would do in the lines
  of Homebrew (`==> Would install 2 formulae:`), which Raycast shows, and `brew config` begins
  with the lines of its own (`HOMEBREW_PREFIX: …`);
- `brew update` lists the packages that are new since the last one (`==> New Formulae`), the
  applications for those who have some (`==> New Casks`), then what is behind here, as WailBrew
  reads it. `ferro brew update` lists the first 20 of each, and `--json` all of them
  (`new_formulae`, `new_casks`);
- the options of its manual are all answered: they do what they do there, or the reason why FERRO
  does not is said. `--debug` (`-d`) shows the details of `ferro --verbose`. Those about what is
  always so here are accepted (`--force-bottle`, `--retry`, `--no-wait`), and those about
  compiling, or about another system than this one, are refused. `list -l`, `deps --tree --prune`,
  `deps --brewfile`, `--prefix --installed` and `--prefix --unbrewed` answer as Homebrew;
- `brew deps --graph` writes the graph of what needs what, in the language of Graphviz, as with
  `--dot`: Homebrew sends it to a web site that draws it, and FERRO sends it nowhere;
- the few packages that do nothing without Xcode (`swiftlint`, `sourcery`…) are refused on a Mac
  that does not have it, or has an older one, with the version they need. `brew info --json` lists
  what a package needs that is no package, in `requirements`;
- `brew vulns` takes `--brewfile`, `--severity`, `--fix-available`, `--no-fix-available` and
  `--fix-type=released` or `unreleased`. The other types are about corrections that are only in the
  sources, which FERRO does not read. One that nobody rated is never left out;
- `brew vulns --json` has the form of Homebrew's, and exits with 1 when there are some. `complete`
  is `true` only when nothing is unknown, which is
  [rare](../commands/README.md#ferro-audit---vulnerabilities-package).

Ansible, Salt, pyinfra and topgrade were run for this, on Linux, with FERRO as `brew`; for the
others, their code was read, and each command they give was run.

### A command that is not there, or not installed

```sh
ferro brew exec jq . file.json                      # installs jq if it is not here, then runs it
ferro brew exec --formulae=jq,yq -- ./script.sh     # a script, with the packages it takes
ferro brew command-not-found-init                   # the line that has your shell say
                                                    # which package has a command
```

- `exec` (or `x`) finds the packages before anything else on the `PATH`, with all that they need,
  linked or not. What it installs stays installed. Its own messages are on the standard error.
- With `command-not-found-init`, bash, zsh and fish name the package to install (`ferro
  install htop`); not the bash 3.2 that macOS comes with, which cannot be asked to. A file of your shell that loads the one of Homebrew
  (`Library/Homebrew/command-not-found/handler.sh`) no longer finds it once Homebrew is aside:
  `ferro brew retire` names these files before it does anything.
- `ferro brew pyenv-sync`, `nodenv-sync` and `rbenv-sync` have these tools find the versions of
  Python, Node.js and Ruby that are installed, with the links that Homebrew makes.
- `ferro brew tab --installed-on-request jq` (or `--no-installed-on-request`) says whether a
  package is there for itself: `autoremove` never takes one that is.
- **A package that has another name now** takes it as soon as something that is installed or upgraded
  needs it, and is still found by all the names it had.
- **Before it uninstalls**, FERRO looks at what the others need. When the receipt of one is too old to
  say it, the catalog does.
- **What was compiled here by Homebrew** keeps what it was compiled with: `autoremove` leaves it.

### The libraries that programs load

```sh
ferro brew linkage git          # the libraries its programs load, and the packages they are of
ferro brew linkage --test       # of all that is installed: only what is wrong
ferro brew linkage --reverse jq # each library, with the files that load it
```

`ferro brew linkage` reads the programs themselves, of macOS as of Linux, and tells which libraries
are not here (`Missing libraries`, `Broken dependencies`). With `--test`, the exit code is 1 when
something is wrong, and `--strict` looks at more; the lines are those of `brew linkage`, and
`--json` has them for a script. An installation does the same for what it brings, and says so when
a program would not start. The packages that use a library are upgraded with it; those that stay as
they are, pinned or of another source, are named when they do not find it any more. `ferro doctor`
names all of them.

- Loading a library of a package that is needed only by another one, or by none
  (`Indirect dependencies`, `Undeclared dependencies`), is for those who write the formulas:
  the program starts.
- macOS keeps its own libraries in one file, that FERRO does not read: what is under `/usr/lib` or
  `/System` is taken to be there.
- What a program loads once it runs (its plug-ins) is not known.

Before 0.76, some programs installed by FERRO on Linux had a wrong path to their libraries, and did
not start: Neovim 0.13.0 was one. `ferro doctor` and `ferro brew linkage --test` name them, and
`ferro brew reinstall` corrects them.

### What Homebrew was told

The settings you, or the administrator of the machine, gave to Homebrew go on counting: the
variables of the shell, then `/etc/homebrew/brew.env`, `<prefix>/etc/homebrew/brew.env` and
`~/.homebrew/brew.env` (or `$XDG_CONFIG_HOME/homebrew/brew.env`), each before the ones that come
earlier. With `HOMEBREW_SYSTEM_ENV_TAKES_PRIORITY`, the first file has the last word. `ferro brew
config` shows what they say, and what is `for Homebrew only`. As for Homebrew, `0`, `false`, `no` and
`off` are a no for those that are read so (`HOMEBREW_UPGRADE_GREEDY=0`); any word sets the others.

| Variable | What FERRO does |
| --- | --- |
| `HOMEBREW_FORBIDDEN_FORMULAE`, `…_CASKS`, `…_TAPS`, `…_LICENSES`, `…_CASK_ARTIFACTS`, `HOMEBREW_FORBID_CASKS` | Refuses them, also when something else needs them, and says who forbids it (`HOMEBREW_FORBIDDEN_OWNER`, `…_CONTACT`) and in which file |
| `HOMEBREW_ALLOWED_TAPS` | Installs nothing from the other sources than these |
| `HOMEBREW_NO_SUDO` | Refuses, before anything begins, an application that needs the administrator |
| `HOMEBREW_NO_VERIFY_ATTESTATIONS` | Does not look at [who made](#what-is-checked) the packages, unless `security.attestations` or a policy requires it |
| `HOMEBREW_NO_UPGRADE_QUIT_CASKS` | Upgrades an application without closing it, as `--no-quit`: it is the old one until it is opened again |
| `HOMEBREW_BOTTLE_DOMAIN`, `HOMEBREW_ARTIFACT_DOMAIN`, `HOMEBREW_API_DOMAIN` | Asks this mirror first, then the usual address. With `HOMEBREW_ARTIFACT_DOMAIN_NO_FALLBACK`, packages and applications come from the mirror alone |
| `HOMEBREW_DOCKER_REGISTRY_TOKEN`, `HOMEBREW_DOCKER_REGISTRY_BASIC_AUTH_TOKEN` | Tells the mirror of `HOMEBREW_ARTIFACT_DOMAIN` who asks, for its packages, and nobody else |
| `https_proxy`, `http_proxy`, `all_proxy`, `no_proxy` in these files | Goes through these proxies for all it downloads, `socks5://` too |
| `HOMEBREW_DOWNLOAD_CONCURRENCY`, `HOMEBREW_CURL_RETRIES` | Prepares that many packages at the same time (16 at most), and tries a download again that many times (10 at most), unless `download.parallel` and `download.retries` say otherwise |
| `HOMEBREW_NO_AUTO_UPDATE` | Keeps the catalog that is here until `ferro update` or `ferro brew update` |
| `HOMEBREW_NO_UPDATE_REPORT_NEW` | Leaves out of `brew update` the packages and applications that are new |
| `HOMEBREW_CASK_OPTS` | Uses its directories, its language, `--require-sha` and `--no-binaries` |
| `HOMEBREW_NO_EMOJI`, `HOMEBREW_INSTALL_BADGE` | Under the name of `brew`: nothing, or this, before what was installed |
| `HOMEBREW_NO_COLOR`, `HOMEBREW_COLOR` | No colors; or colors in a pipe too, for those who call `brew` |
| `HOMEBREW_UPGRADE_GREEDY`, `HOMEBREW_UPGRADE_GREEDY_CASKS` | Also upgrades the applications that update themselves: all, or these |
| `HOMEBREW_NO_UPGRADE_AUTO_UPDATES_CASKS` | Leaves the applications that update themselves to do it, also when they are late |
| `HOMEBREW_NO_INSTALL_UPGRADE` | Leaves what is installed at its version when `install` names it again: it is said how to upgrade it |
| `HOMEBREW_NO_PATH_SHADOW_CHECK` | Does not look for the commands that others come before on the `PATH` |
| `HOMEBREW_NO_CLEANUP_FORMULAE` | Leaves them alone in `cleanup` and `autoremove`, by any of their names, and keeps all their versions |
| `HOMEBREW_NO_INSTALL_CLEANUP` | Keeps, after an upgrade, the versions older than the one before it too |
| `HOMEBREW_CLEANUP_MAX_AGE_DAYS` | Removes in `cleanup` the downloads of Homebrew after that many days, 120 otherwise |
| `HOMEBREW_NO_AUTOREMOVE` | Under the name of `brew`: `uninstall` leaves what came with a package, even when nothing needs it any more |
| `HOMEBREW_BUNDLE_…`, `HOMEBREW_EDITOR` | See above |

- What a mirror sends is checked as ever: the catalog is signed by Homebrew and has the digest
  of each package. One that is wrong is not used. Its address must be in `https` (or on this
  machine) and hold no password.
- `homebrew.api` and `homebrew.bottles` in the settings of FERRO go before these mirrors.
- These prohibitions are about the packages of Homebrew. For those of FERRO's registries too, and
  for a whole team, see [the policy](../policies/README.md).

### What FERRO never does

- It does not upgrade a database across versions that cannot read its files
  (PostgreSQL, MySQL, MariaDB). The package is held, and FERRO names the one that
  continues it.
- It does not upgrade a pinned package or application, nor uninstall it (or anything that is to
  go with it) before `ferro unpin`, unless `ferro brew uninstall --force` says so; and it does not
  touch one compiled here or that comes from another source.
- It does not work as root in a prefix that belongs to another user, and never runs
  `sudo` without showing the command. Each one is shown just before it runs, whole, with
  the paths it is given, on standard error: also with `--quiet`, and as
  `{"administrator": "sudo …"}` with `--json`. `sudo /usr/bin/true` only has the password
  asked while everything can still be as it was.
- It does not remove a package that others need, unless `ferro uninstall --force` or
  `ferro brew uninstall --ignore-dependencies` is given.

### If it is interrupted

[Ctrl+C](../commands/README.md#ctrlc-during-an-installation) stops an installation
between two packages, and FERRO says what is done and what is not.

Every change is written in a journal before it is made. If FERRO is killed or the
machine stops, the next command that changes something first undoes what was not
finished. A power cut is no exception: a package is on the disk, not only in the
memory of the system, before anything leads to it, and all that was done is there
before the journal says that it is finished. This is
[tried](../development/README.md#power-cuts) on Linux, not on a Mac.

If Homebrew, or you, changed the same package meanwhile, that stays: FERRO only undoes
what it recognises as its own. A configuration you edited stays in its place, and if the
version before was removed (`brew cleanup`), the new one stays and its installation is
finished. What was there first and can no longer go back is kept in
`var/homebrew/ferro-replaced/` of the prefix, and FERRO says where. While Homebrew is
working on that package, FERRO leaves it as it is, for the next command, as it does with
a change that cannot be undone; the other packages can still be changed.

After an upgrade, the previous version is kept: `ferro switch <package> <version>` goes back to
it, `ferro brew cleanup` removes it. As in Homebrew, that leaves a version compiled here from
the newest sources (`HEAD`), and one that something still needs, as its `.keepme` says. Without
the name of a package, it also removes the links of the prefix that lead nowhere and its empty
directories, whoever made them, as Homebrew does (`--prune-prefix`: only these; `-n` shows
them), and what a Homebrew that was stopped left halfway: what it had opened, once an hour has
passed and unless a Homebrew is at work, and the version it had put aside to install it again,
when that version is there.

It also looks at what Homebrew downloaded (`~/Library/Caches/Homebrew`, `~/.cache/Homebrew`, or
`HOMEBREW_CACHE`), which nobody else removes once FERRO works in its place. The rules are its
own: a download goes when its version is neither installed nor the latest, or after 120 days.
`-s` removes those of what is not installed too, `--prune=30` what is older than 30 days and
nothing else, `--prune=all` everything; the last one empties the cache of FERRO as well. What
came within the hour and nothing names stays, as it may still be downloading, and so does what
FERRO does not recognise as a download. With names, only theirs are looked at.

## Homebrew and FERRO at the same moment

Each takes the locks of the other: a package that one of them is changing is refused by the other,
which says so. One case is not covered by these locks. When Homebrew is downloading a package that
FERRO installs meanwhile, it does not look again, and puts its own copy *inside* the one that is
there (`Cellar/ffmpeg/9.1/9.1`). The package works, and that copy does not: `ferro doctor` says
it, and `ferro brew cleanup` removes it.

A Homebrew that was stopped (Ctrl+C, a closed terminal, a power cut) may leave a package halfway:
its files are there, and nothing leads to them, or only some links do, or the version before was
unlinked and the new one is not in use. Homebrew then says that it is already installed. FERRO
installs it again, when it is asked for, needed by another package or upgraded, and says so;
`ferro doctor` names those there are. One that you unlinked yourself is none of these, and stays
unlinked.

The same goes for an application, a font or a command of a cask. Homebrew writes its receipt last:
without it, or with the one of the version before, FERRO installs it again, or removes it with what
the catalog says of it, and clears the `.upgrading` directories that an upgrade left. What its
vendor's programs would run then is told before, as always.

Homebrew also remembers which libraries each package loads. FERRO takes out of that memory the
packages it changes, so that `brew linkage` and `brew upgrade` look at what is there now.

## When the catalog has moved on

Homebrew's catalog only describes the last version of each package. With each one that is
installed, FERRO keeps what the catalog said of that very version: its steps, its service,
what it needs, the address and the SHA-256 of its file. That serves once the catalog has a
newer version, no longer has the package, or cannot be reached:

```console
$ ferro brew postinstall jq
jq: the steps are those of 1.8.2, as Homebrew's catalog of 2026-12-27 described it
✓ jq           done again

$ ferro brew reinstall jq
warning: jq is put back at 1.8.2, as Homebrew's catalog of 2026-12-27 described it: Homebrew has 1.8.3 now (`ferro upgrade jq`)
```

- **Installing again puts back the version that is there**, from the cache, or else from the
  servers of Homebrew if they still have it: `ferro brew reinstall`, `ferro install --force`,
  applications too. The digest and the policy are asked for as for any installation. The package stays pinned, linked and asked for as it was. A
  package that Homebrew has disabled since can be put back too, and FERRO says that it is.
- **Called `brew`**, once [Homebrew is put aside](#taking-over-from-homebrew), `reinstall` does as Homebrew's:
  it takes the newer version when the catalog has one that installs here, and only puts back the one
  that is there when it has none. A package that is pinned stays as it is: `reinstall` says so, goes
  on with the others and ends as a failure.
- **The services, the steps, what a removal undoes, `deps --installed` and `missing`** are about the
  version that is installed.
- **`info <package>` and `deps <package>`** are about the version Homebrew publishes now, as with
  Homebrew, and `info` says which one is installed too. About the installed one when the catalog no
  longer has the package or cannot be had, `info --json=v1` and `--json=v2` too.
- **The catalog of today comes first** for the version it has. When the other one is used,
  FERRO says so, with its day; `--json` gives it as `described_on`.
- **Not everything can be put back.** For a package that nothing was kept of (installed by an
  older FERRO or by Homebrew, and already behind the catalog), the newer version takes its
  place, and FERRO says so first; if there is none, it is refused. An application whose vendor
  publishes no fixed file has no digest, and is not put back at an older version; one that
  updates itself is installed at the version of today. What a package needs and is not there any
  more comes at the version of today, and FERRO says so when it was another one.
- **An installation that was interrupted is put right first**, before FERRO looks at what is there to
  plan the next one, whatever it is about.

What is kept is in `homebrew/entries` of [FERRO's directory](../architecture/README.md#storage),
and nothing of it in Homebrew's prefix. It is written before the package is put in place, or,
for what Homebrew itself installed and FERRO takes care of, before another catalog is
downloaded, with the next installation, and when Homebrew is put aside. It goes with the version,
once no prefix that FERRO used has it and nothing [may bring it back](#coming-back). A file there
that is damaged, or was changed, is not used, and FERRO says so.

## Intel Macs

Homebrew no longer compiles for Intel Macs. What it does not compile any more is refused there, and
FERRO's own registry comes first: when it has the package, that is what the refusal names. When it
does not, the last version Homebrew compiled for these Macs is still on its servers, as its catalog
of 27 August 2026 had it, and FERRO can install it. Only if you ask, at each installation:

```console
$ ferro install wget
error: wget cannot be installed, because of libunistring, which it needs: Homebrew publishes no
compiled package of it for Intel Macs, for which it no longer compiles new versions. The last one it compiled for Intel Macs, 1.25.0 of 2026-08-27, is still there: neither it
nor the 5 other packages needed get corrections any more. To have it all the same: `ferro brew install
--last-intel wget`

$ ferro install --last-intel wget
  libunistring 1.4.2 (homebrew, the last one for Intel Macs), dependency
  …
  ca-certificates 2026-12-03 (homebrew), dependency
  openssl@3 3.6.3 (homebrew, the last one for Intel Macs), dependency
  wget 1.25.0 (homebrew, the last one for Intel Macs)
warning: 6 of these 8 packages are the last ones Homebrew compiled for Intel Macs, as of 2026-08-27:
they get no corrections any more, not even of security. Once installed, `ferro audit --vulnerabilities`
says what is known against them
Install all the same? [y/N]
```

- **Nothing corrects them any more.** A vulnerability found since then stays. `ferro audit
  --vulnerabilities` says what is known against them, and that the version which corrects it is not
  compiled for these Macs. `ferro outdated`, `upgrade` and `doctor` never call them up to date;
  `info` and `search` say which version it is, and of what day.
- **Only by the option.** No upgrade, bundle, snapshot of another machine, package of FERRO that needs
  one, nor `ferro ui` brings one: each is refused, with the command to run. `ferro brew reinstall`
  needs the option too. `--yes` answers the question, it does not take the place of the option. Going
  back to one that was on this very machine (`ferro rollback`, `ferro snapshot restore`) is allowed,
  and said.
- **The catalog of today comes first.** What Homebrew still publishes for these Macs is taken from it,
  if all it needs is there too; if not, the package is wholly the one of 27 August. A library that is
  already there is never replaced by an older one. FERRO refuses a package compiled with a library whose
  interface has another number (`compatibility_version`) than the one there is, and warns when that
  library has the same number but is older than the one it was compiled with.
- **Renamed since**, it is found by both names, and it is still one of the last ones once
  Homebrew's new name is its own.
- **The word of FERRO, not of Homebrew.** Homebrew keeps no signed catalog of that day. This one was
  made from the text of its formulas at the last commit of that evening, and is in FERRO for Intel Macs.
  Each file comes from Homebrew's servers and is checked by the SHA-256 written in its formula, but no
  signature of Homebrew says that this list is right. So a policy with `require_signed_registry` refuses
  them, and `allow_last_intel = false` in [`[versions]`](../commands/README.md#ferro-policy-show--test---file-f--apply-file---force--clear)
  refuses them alone. Their [build attestation](#what-is-checked) is looked for, and
  a false one is refused; most have none, and they are installed without, unless
  `security.attestations` is `required` or a policy requires one.
- **How long.** As long as Homebrew's servers have the files, which nobody promises: they are not
  FERRO's. A file that was installed stays in the cache as [any other](#coming-back). It goes on
  without any catalog of Homebrew, the day it publishes none for these Macs: FERRO then says so, asks
  again every few minutes in case it was a mistake, and calls nothing up to date.
- **For macOS 14 and later**, as Homebrew's of that day.
- **Homebrew understands the result**: the receipts are those it wrote then.

On 27 December 2026, 8,267 packages of Homebrew could be installed on an Intel Mac with this option and
all they need, instead of about 2,400. Its list has all those that had a file for these Macs on 27
August, 8,383. conda-forge and MacPorts still build for Intel Macs: for a program that faces the
Internet each day, look there first. [How the list is
made](../development/README.md#the-last-catalog-for-intel-macs).

## Coming back

```console
$ ferro upgrade --yes
✓ oniguruma    6.9.9 → 6.9.10
✓ jq           1.7.1 → 1.8.2: jq

$ ferro rollback
Undoing #13: upgrade oniguruma 6.9.10 (homebrew)
Undoing #14: upgrade jq 1.8.2 (homebrew)
  oniguruma 6.9.10 → 6.9.9 (homebrew), which is still here
  jq 1.8.2 → 1.7.1 (homebrew), which is still here
Do this? [y/N]
```

- **[`ferro rollback`](../commands/README.md#ferro-rollback-package---all----transaction-id)** undoes the
  last command that changed packages or applications of Homebrew, as a whole, with what came or
  went for them: an upgrade, an installation, a removal. The one before it comes next, once this one is
  undone. When nothing of it can be, or when it was all undone already by a rollback that was cut at its
  very end, nothing older is undone in its place: FERRO says why, and which command goes further back.
- **[`ferro snapshot`](../commands/README.md#ferro-snapshot)** writes down all of them with the rest:
  versions, asked for or only needed, linked, pinned, and the services that run. `restore` makes them
  that again. All of it is in what it shows before it asks, the services to start and the directories
  chosen for applications too.
- **The same version, or nothing.** What cannot come back stays as it is, and FERRO says so before it
  changes anything, with the reason; the command then ends as a failure. There is one exception: when a
  package that comes back needs another one that is not there, and that cannot come at the version it
  had, the one of today comes with it, and FERRO says which.
- **Everything is there first.** The files are downloaded and checked before the first package changes.
  Without a network, with a full disk or after Ctrl+C at that moment, nothing is changed. The others come
  back without a file only once that is accepted: at a terminal, FERRO names those it could not have and
  asks. With `--yes`, `ferro snapshot restore` goes on without what is no longer published, or is not the
  file Homebrew signed, and nothing else does. Each package then goes from one version to the other in
  one step.
- **One file does not keep the rest back.** `--without <package>`, for `rollback` and `snapshot restore`,
  leaves that one as it is, and what cannot come back without it. FERRO's own packages of a snapshot
  are restored too.
- **A pin comes back with its version**, and is not put on another one that comes in its place.
- **No command is lost.** A version whose commands are now those of another package, which stays, does
  not come back.
- **What someone changed since is left alone**: another version, one that `brew` installed again, one
  that is pinned (at the version it is to have, it stays pinned), or a dependency that was asked for
  since. So is a library that a program was put
  in place with, if the program stays and an older library may not do.
- **Homebrew understands the result**: links, pins and receipts are those it writes.

How long one can come back:

| What is needed | How long it is kept |
|---|---|
| The version before, in the prefix: nothing else is needed | Until the next upgrade of the package, which keeps the one it replaces and removes those before; or until `ferro brew cleanup`, or `brew cleanup`, which `brew upgrade` runs by itself |
| What the catalog said of a version | As long as it is installed, in a saved snapshot, or in a command that has one of the last 20 operations of the history; all of the last command that is not undone yet, however many packages it changed and whatever came after; and what is left of one whose undoing was stopped, until it is finished or the package changes |
| Its file, in the cache | The same, but for snapshots. `ferro cleanup --all` and `ferro cache clear` take it away |
| Its file, elsewhere | As long as Homebrew's servers, or your [mirror](../commands/README.md#ferro-mirror), have it |

A snapshot does not hold the files: without them in the cache, it needs a network, and that they
are still published. `snapshot create` names what it already knows could not be put back: what
nothing was kept of (Homebrew installed it, and its catalog or its tap has another version
already), and the applications that update themselves or have no digest.

Some applications have their own program write their completions for the shell, as in Homebrew: it
runs at the installation, once for each shell, with your rights, as it would if you had typed its
name.

An installation script of an application is not undone, and the steps that Homebrew runs after an
installation are not run again for a version that is still in the prefix, as `brew switch` did.

The data of a program (a database in `var`, its settings in `etc`) stays as it is: going back to a
version does not take it back. The files of PostgreSQL say which major version made them: FERRO refuses to
bring back another one. Those of the others (MySQL, Redis) do not: it only warns that the older version may
refuse them.

## When Homebrew's servers are gone

What is installed goes on working, and can be put back, upgraded or not. To install a package
again, or on another machine, FERRO needs its archive and the signed catalog that names it:
[`ferro mirror`](../commands/README.md#ferro-mirror) keeps both, on a disk or on a server of yours.

```sh
ferro mirror create /media/disk/mirror                 # while they are there
ferro config set download.mirror /media/disk/mirror    # they come from it from now on
```

The archives in it are those Homebrew compiled, and its catalog is as Homebrew signed it: they are
checked as if they came from Homebrew, on any machine, and no key of anyone else is needed. The
applications are there too, from their vendors, when these give a digest in the catalog. Nothing newer
ever comes from a mirror alone: it holds what there was the last time it was updated.

Once Homebrew no longer publishes a catalog, for Intel Macs for instance, `ferro mirror update` keeps the
last one that is there, says its date, and [goes on with the rest](../commands/README.md#when-something-is-no-longer-published).

## What is checked

- **The catalog** is the one Homebrew signs. FERRO verifies its signature (PS512)
  with the public key of Homebrew, which is in FERRO, before reading it. The one exception is
  what was last compiled [for Intel Macs](#intel-macs), which has to be asked for.
- **Every package** is checked against the SHA-256 of that signed catalog before it is
  unpacked, then unpacked like FERRO's own: nothing can be written outside of it, and its links
  may lead only inside the prefix.
- **Who made it.** Homebrew publishes with each package it compiles an attestation signed by its CI,
  through [Sigstore](https://www.sigstore.dev). FERRO asks for it while the package is downloaded, and
  verifies it on this machine, with no account and no other program: it must be about this very package,
  and be signed by one of the four workflows of `Homebrew/homebrew-core` that publish them, from its main
  branch, or by the one that signed in one go those published before the spring of 2024. A false one stops the
  installation before anything changes. So does a missing one on Linux and on a Mac with Apple Silicon since
  macOS 15, when the package comes straight from Homebrew's registry; from a [mirror](#what-homebrew-was-told), on
  another Mac, or for the package of another tap, which only has to be signed by its own repository, it is installed
  without (unless the tap says, in its `attestations.json`, that each of its packages has one), and so is an older version that is brought back: before December 2026, they had none. `security.attestations` says otherwise: `required` wants one from everywhere, applications
  aside, which have none, and `off` looks at none, as `HOMEBREW_NO_VERIFY_ATTESTATIONS` does.
  `ferro info` and `ferro verify --json` say who made a package that is installed, and `ferro brew verify`
  asks it of any other. The attestation stays in the cache: a
  package that is already there is not asked about again.
- **The formulas are never executed.** What has to be done after an installation comes
  from the signed catalog as a list of simple steps, which FERRO carries out itself. A
  step FERRO does not know is an error, never skipped in silence. A package whose
  instructions exist only in Ruby is refused before anything is downloaded; in Homebrew's
  own catalog there is none left (27 December 2026: 0 of 8,804, 166 with steps).
- **`ferro verify`** compares every file with what was put in place, and `--deep` with
  the archive Homebrew signed, prepared again. A package that Homebrew installed has no
  such record: FERRO says so.
  Applications are not covered: some change themselves.
- **`policy.toml`** applies, to installing, upgrading and going back to a version with
  `ferro switch`: `homebrew` is the name of the registry (`homebrew/ffmpeg` names one of its
  packages), and `ferro policy test` judges all that Homebrew has here, whoever installed it.
  What comes from another tap is also judged by the name of that tap, and by what the policy
  asks of a registry that is not signed. A policy without services, or that
  requires a hardening, [refuses to start](../commands/README.md#ferro-policy-show--test---file-f--apply-file---force--clear)
  those of Homebrew, which run as Homebrew describes them.

`homebrew.enabled = false` (or `FERRO_HOMEBREW=0`) turns all of this off.

## What comes from another source

Homebrew has other sources of packages than its own, the *taps*: those of companies and of
projects. FERRO installs from them too, packages and applications:

```sh
ferro install hashicorp/tap/vault          # by its full name
ferro install --cask nikitabobko/tap/aerospace
```

A formula or a cask of a tap is a program in Ruby. **FERRO does not run it: it reads it**, follows
what it understands, for this system, and refuses the rest before anything changes, with the line
that it does not follow. Nothing is guessed.

- **To name it in full is to ask for it.** A tap is never looked in for a name you did not
  give in full, unless [you added it](#add-a-source).
- **What it can be:** a program already made, whose file gives the address and the SHA-256, or a
  package that the tap compiled (its *bottle*). One that has no SHA-256, that is compiled on
  your machine, or that carries other sources, is refused.
- **What it asks of the machine**, a version of macOS or macFUSE for instance, is looked at first, also
  when its tap says it with a condition of its own. FERRO then tells you what is missing.
- **What it needs** comes from Homebrew's own catalog, or from the same tap. What comes from
  a third one is to be installed first, by its full name: you are told which.
- **It is installed as Homebrew does it**, with the same files, links, modes and receipt:
  Homebrew lists it, upgrades it and removes it like its own.
- **Its service can have a name that its formula chooses** (`com.acme.agent`). `ferro brew services`
  starts it, stops it and shows it under this name, also after an upgrade that changed it.
- **What Ruby would make of its words is what FERRO makes of them**: the parts of a version, a list
  that grows, what is asked by default. A file that is there or not decides once the archive is
  open.
- **Its completions for the shell** are there when its archive has them. When its formula runs the
  program to make them, FERRO does not run it, and says so.
- **What its formula does after** (`post_install`, `post_install_steps`) changes only what is its
  own: the package, `etc` and `var`. A formula that would write elsewhere is refused before anything
  is downloaded, and a link that its archive carries leads nowhere out of there. Homebrew's own
  formulas come from a signed catalog; these do not. The commands that it runs are shown before
  you say yes: its own programs by name, the others with all that they are given.
- **What a cask does after** (`postflight`) follows the same rules as for Homebrew's own; the
  programs that it runs are shown, and wait for your yes. What it would do once it is removed, in
  code that only Homebrew can run, is not done: FERRO says so when it installs it.
- **When its tap renamed it**, the former name gives the new one. When the tap left it to Homebrew,
  to another tap, or has it as an application now, FERRO says which one to install; for one that is
  installed, `ferro outdated` and `ferro upgrade` say how to go on with it.
- The [policy](../policies/README.md) judges it by the name of its tap, as something no registry
  signed. The settings of Homebrew count too: `HOMEBREW_FORBIDDEN_TAPS`, `HOMEBREW_ALLOWED_TAPS`.

A tap is not signed as Homebrew's catalog is: what protects you is its address on GitHub, read
over HTTPS, and the SHA-256 in its file. Whoever can write there chooses what you install, as
with Homebrew.

Of the 100 formulas and the 100 casks that people install most from other taps, FERRO follows, on a Mac
with Apple Silicon, 82 formulas (94 % of their installs) and 97 casks (99 %), read on 29 December
2026. What remains is mostly compiled on the machine, or taken from Git.

### Add a source

```sh
$ ferro brew tap acme/tools
acme/tools is added: github.com/acme/homebrew-tools
$ ferro install app
```

From then on, a name that neither FERRO's registries nor Homebrew's catalog have is looked for
there too. An address on GitHub can follow the name, when the repository has another one. Nothing
is copied on the machine. `ferro brew tap` lists the sources, `ferro brew untap acme/tools` takes
one away, once nothing that came from it is installed: it says what is. With `--force`, it uninstalls
it first.

### Never mixed up

A package or an application of another tap can have the name of one of Homebrew's catalog, which is
another one. FERRO does not mix them up:

- `ferro install app` leaves the installed one as it is, says where it comes from, and how to have
  the other one: uninstall this one first;
- its full name is a name for every command that is about packages of Homebrew:
  `ferro uninstall acme/tools/app`, `ferro pin acme/tools/app`. `homebrew/app` is never this one:
  `ferro uninstall homebrew/app` refuses, and gives its name;
- `ferro info app` describes the one that is installed, with what its receipt says.
  `ferro info homebrew/app` (`homebrew/cask/app` for an application) describes the one of
  Homebrew's catalog.

### Newer versions in another tap

```sh
$ ferro outdated
vault          1.0.0 → 2.2.2  (hashicorp/tap)
```

For each package and each application installed from another tap, and for these alone,
`ferro outdated`, `ferro brew outdated`, `ferro upgrade` and `ferro ui` read one file, its
formula or its cask, in the public repository of the tap on GitHub. `ferro upgrade` installs the
new version, whoever installed the one before, and `ferro rollback` puts that one back. When the
new version is made in a way FERRO does not follow, it says why, keeps the one that is there, and
upgrades the rest.

- **To compare, only its version is read, as text.** What a source, a test or the development
  version says is not taken for it. When a formula does not say it, it is the one in its address, as
  for Homebrew, if there is only one way to read it. One that FERRO cannot read is said to be unknown.
- **The repository** is the one Homebrew recorded for the tap, in its copy of it, also once
  `ferro brew retire` put that aside, or the one you gave to `ferro brew tap`. When it is not known
  (a tap made on this machine, one whose copy is gone), nobody is asked: the repository that has the
  usual name can be of someone else. `ferro brew tap <name>` says that it is that one. A private tap,
  or one of another host, is said not to be readable: FERRO sends no password, no key and no
  cookie, and follows no redirection.
- **It does not make you wait.** All the files have 5 seconds together. What was read serves
  for a day, or until `ferro update`; a tap that does not answer is told, is no failure, and
  is left alone for 5 minutes. What was read of it before is still used, with its date.
- **Who knows it:** GitHub is asked for the file of each of these packages, and so can tell
  that they are probably installed; nothing else is sent. Nothing is asked when there are none.

What was installed from a file, or compiled from its development version, is not compared, and
said so.

`ferro config set homebrew.taps off` turns all of this off: nothing is installed from other taps
any more, and what comes from them is named as not compared. An address there is that of a mirror of
`https://raw.githubusercontent.com`.

## What it does not do

- **Running the Ruby of other sources**: their packages are installed
  [from what their file says](#what-comes-from-another-source). One that is compiled on your
  machine, or that does what FERRO does not follow, is refused, with the line. Only the public
  sources that are on GitHub are read.
- **Compiling with options, or `--HEAD`**: FERRO installs the compiled packages.
  A formula without a compiled package for your system is refused, with the reason.
- **New versions on Intel Macs**: Homebrew no longer compiles for them, and says it will
  stop running there in or after September 2027. On 27 December 2026, 2,419 of its 8,806
  packages could still be installed there with everything they need (2,418 on macOS 26),
  at the version last compiled; those that hold nothing for a given processor are still
  updated. FERRO installs them, and says of the others that Homebrew no longer has them
  for these Macs; [the last ones it had](#intel-macs) come with an option, and are never
  corrected. FERRO's own registry has current versions for Intel Macs, taken from
  the vendors themselves: Python, a JDK, .NET, Node.js, CMake, the Docker client, kubectl, tmux
  and others. A refusal names the one to install instead (`ferro install official/ripgrep`), and
  `ferro upgrade` those of what is installed.
- **`audit`, `watch`, `quarantine`, `conflict`** are about the packages of FERRO's own
  registries only, and say so. `ferro verify --deep` compares those of Homebrew with what it
  signed, `ferro brew unlink` takes the commands of one off the `PATH`, and none is ever
  installed over the file of another. `ferro audit --vulnerabilities` is about them too.
- **`use`**: a version for one directory. Homebrew has one place for all the versions of a
  package, and one of them at a time in use: `ferro switch` changes it, for every directory.
- **Going back further than what is kept**: see [how long one can](#coming-back).
