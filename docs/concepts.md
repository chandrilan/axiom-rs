# Concepts

The few ideas AXIOM is built on. The order of every run: [runs.md](runs.md). All commands: [commands.md](commands.md).

## The picture

```mermaid
flowchart LR
    subgraph Server["Server (service-node)"]
        T[systemd timers] --> J[jobs]
        J --> S[(services<br/>Docker Compose, AIO)]
        J --> R[(Borg repository<br/>backup disk)]
    end
    subgraph Pi["Raspberry Pi (storage-node), elsewhere"]
        C[(copy of the repository<br/>and snapshots)]
    end
    Pi -- pulls over SSH --> R
    J -- messages --> O([Matrix, mail, ntfy])
    Pi -- messages --> O
    J -. sign of life .-> H([external heartbeat service])
```

## Roles

One program, one configuration format, two roles. `service-node` runs services, backs them up and watches them. `storage-node` keeps the second copy. The role decides which jobs and settings exist, not how they work. One machine may have both.

## Tick, job, run, step

| Word | Meaning |
|------|---------|
| Tick | the start every minute that decides what is due |
| Job | an entry of the schedule, such as `nightly` or `storage-pull`; your own scripts are jobs too |
| Run | one execution of a command, with an ID in the log |
| Step | a part of the nightly run, a process of its own |

## Locks: one changing run at a time

| Lock | Protects |
|------|----------|
| maintenance | services, packages, containers |
| repository | the Borg repository, shared for readers such as the Pi |
| job | the same job twice |

A run that does not get its lock does nothing, or waits and is repeated by the tick. That is not a failure.

## Run marker: nothing stays half done

A changing run writes `active-run` before it starts and removes it only after its result is checked. A marker that stays means: the run broke off (crash, power cut, kill). The next [recovery](runs.md#recovery) brings services back; until then other changing runs do not start.

```mermaid
stateDiagram-v2
    [*] --> Clean
    Clean --> Running: run writes the marker
    Running --> Clean: result checked, marker removed
    Running --> Broken: crash, power cut, unverified result
    Broken --> Clean: recovery verified
```

## Services, groups, snapshots

`services.toml` is the single definition: each service with its Compose project, its paths and what it `needs`. Backup targets and start order follow from it. Services that need each other form a **group**: they stop, are snapshotted and start together.

A **snapshot** is a frozen view of a Btrfs folder, made in a moment. It makes the standstill short. Snapshots lie on the same disk as the data, so they help against mistakes and bad updates, not against a dead disk.

## Three lines of defence for data

| What | Where | Helps against | Kept |
|------|-------|---------------|------|
| Snapshots | same disk | a deleted file, a bad update | 3 nights |
| Borg archive | backup disk of the server | a dead data disk | 30 days, 6 months |
| Copy on the Pi | another building | fire, theft, a compromised server | 7 days, 4 weeks, 6 months |

## Fail closed

If AXIOM cannot tell whether something is safe, it treats it as not safe: an unclear AIO state blocks updates, output in an unknown format is an error and never "healthy", and no update that needs a backup runs without a confirmed one.

## Messages

| Kind | When |
|------|------|
| Info | results; one nightly report |
| Alert | something needs you; new or worse, not repeated all the time |
| All-clear | a reported problem is over |

The channels are tried in order, and what none accepts is kept and sent later. A server without power cannot report itself; for that there is the [heartbeat](operations.md#setting-up-a-dead-mans-switch).

A finding that fixes itself (a busy repository, one dropped connection) is reported only when it repeats.

## Where things are

| Path | Content |
|------|---------|
| `/etc/axiom/` | configuration, secrets, service definitions |
| `/var/lib/axiom/` | state, history (SQLite), incidents, evidence |
| `/var/log/axiom/` | logs |
| `/run/axiom/` | locks and live state, gone after a boot |

## Cockpit

The optional web page only **shows**; it starts no maintenance. Setup: [configuration](configuration.md#web-cockpit-web). The pictures use invented data.

![Overview: services, what depends on what, disks and the off-site copy](img/cockpit-overview.jpg)

![Services with their state](img/cockpit-services.jpg)

![Traffic from the access logs](img/cockpit-traffic.jpg)

![The last nights, step by step](img/cockpit-night.jpg)
