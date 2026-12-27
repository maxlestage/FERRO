# Policies

A policy is a file that says what may be installed: from which registries, which packages, which
versions, with which proofs. FERRO asks it before it installs, upgrades, restores or starts
anything. This page is for whoever decides for others, or for several machines of their own. All
the rules, one by one, are in [`ferro policy`](../commands/README.md#ferro-policy-show--test---file-f--apply-file---force--clear).

There are two places for one:

| File | Holds for | Who changes it |
| --- | --- | --- |
| `/etc/ferro/policy.toml` | every account of the machine, every profile, every `FERRO_HOME` | who has root |
| `policy.toml` in `~/.ferro` (or in the directory of a profile) | that environment alone | its owner, with `ferro policy apply` and `clear` |

When both are there, a package must pass both. What one of them refuses is refused, so neither can
loosen the other. FERRO reads `/etc/ferro/policy.toml` since 0.53. An older FERRO does not look at
it and says nothing: check with `ferro version` first.

## A school: shared machines, one administrator

The rules hold for every account, those created later included. The administrator writes them once:

```toml
# rules.toml
contact = "the computer room, office 12"   # said with each refusal

[registries]
allow = ["official", "homebrew"]

[packages]
deny = ["nmap"]

[builds]
allow = false

[services]
allow = false
```

```sh
ferro policy test --file rules.toml        # is it valid, and what is here that breaks it?
sudo mkdir -p /etc/ferro
sudo install -m 644 rules.toml /etc/ferro/policy.new
sudo mv /etc/ferro/policy.new /etc/ferro/policy.toml
```

The `mv` puts the new file there in one step: nobody reads half of it. The file must be one that
every account can read (`644`). On macOS the commands are the same.

A pupil then reads:

```
$ ferro install nmap
error: nmap cannot be installed: nmap is denied by the policy /etc/ferro/policy.toml (`nmap`). Ask the computer room, office 12
```

To lift the rules, remove the file: `sudo rm /etc/ferro/policy.toml`.

## A small company: each person administers their own machine

The rules: the registry of the company, the official one, one package of Homebrew with what it
needs, and not that bad version.

```toml
# team.toml
contact = "it@acme.example"  # a line of FERRO 0.53

[packages]
allow = ["company/*", "official/*", "homebrew/ffmpeg"]
allow_needed = true          # what these need comes with them

[versions]
deny = ["xz >=5.6.0, <5.6.2"]
```

If a tool puts files on the machines (Ansible, a management profile, a script), let it put this one
in `/etc/ferro/policy.toml`, as above. Nothing else is needed.

Without such a tool, keep the file in the Git repository of the team, and each person applies it:

```sh
git pull
ferro policy apply team.toml
```

It is then the policy of that environment. Each profile has its own: apply it in each of them, or
put it in `/etc/ferro/policy.toml` once, with `sudo`.

To know where a machine stands, its owner sends the report. FERRO sends nothing by itself:

```sh
ferro policy test --json > report.json
```

It has the policies in force, what breaks each of them (`policy` says which), what could not be
judged, and the version of FERRO.

## One person, several machines

The same file on each machine, copied with your other settings:

```sh
ferro policy apply ~/settings/policy.toml
```

`~/.ferro/policy.toml` can also be a link to the file you keep elsewhere. To have the same rules in
all your profiles, put the file in `/etc/ferro/policy.toml`, as in the first case.

## Changing the rules

FERRO reads the files at each command, and again when it begins to change something: a new rule
holds at once, for a command that was waiting for an answer too. Nothing that is installed is
removed or stopped. `ferro policy test` and `ferro doctor` name what breaks the new rules, with the
command that removes or stops it.

Check a file before you give it: `ferro policy test --file` fails on one that is empty, cut short,
or that has a mistake, with the line.

**When `/etc/ferro/policy.toml` cannot be read** (a typing error, the wrong rights, a rule of a
newer FERRO), the rules do not go away, and the machines do not stop:

| What happened | What FERRO does |
| --- | --- |
| It was read before, and cannot be now | The last one that could be read holds in its place. Each command says so, with the file, the line and the reason |
| It was never read here | What installs or starts something is refused. The rest works: `list`, `exec`, `uninstall`, `doctor` |
| It is not there any more | There is no policy of the machine any more |

The last one that could be read is kept in `~/.ferro/policy/machine.toml`, for this user alone.
Each `FERRO_HOME` has its own copy: a home that never read the file has none. A link that leads
nowhere is a file that cannot be read, and not the absence of one.

`contact` is a line of FERRO 0.53. In `/etc/ferro/policy.toml` it disturbs nobody, as an older FERRO
does not read that file. In the policy of an environment, an older FERRO does not know the line and
refuses to install anything: *unknown field `contact`*. Add it there once everybody has 0.53.

## What a policy does, and does not

| A policy does | A policy does not |
| --- | --- |
| Stop a mistake: a bad version, an unknown registry, the wrong package | Stop someone who wants to: they can run an older or a modified `ferro`, or change the policy of their own environment |
| Hold for `ferro`, all its profiles, and what it does with the packages of Homebrew | Hold for `brew` itself, `curl \| sh`, `cargo install`, `pip`, or an application downloaded by hand |
| Name what is installed and breaks it, installed by `brew` included | Prove to the administrator that a machine follows it |
| In `/etc`: resist a user without root, whatever `FERRO_HOME`, profile or setting they choose | Resist a modified or an older `ferro`, which does not read it, nor a user who hides `/etc/ferro` from it, as a container does (`unshare`, `bwrap`): a Linux that lets users make namespaces lets them do so |
| Refuse | Install, remove or stop anything, or change a setting |

Two more things to know:

- a registry is only a name for `registries.allow`. With `allow = ["company"]`, someone can add a
  registry of their own under the name `company`. `require_signed_registry = true` asks for a key,
  which they would have to make too: it is a deliberate act, and no policy prevents it;
- everybody can read a policy. Put no secret in it.

One policy for many machines without a tool that puts files on them, carried by a signed registry,
is [to come](../development/README.md#roadmap-from-040).
