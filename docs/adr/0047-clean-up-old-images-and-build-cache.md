# 0047. Clean up old images and build cache, and show what Docker's memory is

- Status: ✅ Accepted (2026-12-31)
- Date: 2026-12-31

## Context
After a deploy goes live, Crabploy keeps the three newest images it built for the app and removes older ones ([ADR 0028](0028-build-on-the-server.md)). Everything else stays: every version pulled from a registry, builds that failed, and the build cache. A small server's disk fills up until a deploy fails with "no space left". The way out was SSH and `docker system prune`, which knows nothing about rollbacks: it removes the image an app would roll back to.

The Server screen had a second blind spot. Its memory breakdown showed "Docker" as one number and counted containers Crabploy did not make under "Linux and other", so nobody could tell what a full server was full of.

Dokploy has buttons to clean images, volumes, containers and the build cache, and a daily run that cleans all but the volumes ([its docs](https://docs.dokploy.com/docs/core/web-server)). We looked at what it offers, not at its code.

## Decision
**One plan decides what may go.** The server makes it from what Docker and the store say, in one function (`clean::plan`):

| Group | What it is | A person | The daily run |
| --- | --- | --- | --- |
| Old app images | An app's images that no container uses and no rollback can go back to, builds that never went live, untagged leftovers | picked | yes |
| Build cache | What no build uses now | picked, all of it | only what was not used for 7 days |
| Other unused images | Images of no app here that no container uses | not picked | never |
| Stopped containers | Containers Crabploy did not make | not picked | never |

**Never removed, by anyone, whatever a request asks:** volumes, running containers, an image any container uses (stopped ones too), an image a kept deploy that was live once names, and Crabploy's own containers. There is no code for removing a volume. When Docker or the store does not answer, the run stops: doubt never shortens the list of what is needed.

**See first, then remove.** The dashboard and `crabploy server clean` show the plan and send back the exact ids. The server makes the plan again and removes only what is in both, one by one and never forced, so Docker refuses what came into use in between.

**Nothing else runs meanwhile.** A clean-up is refused while a deploy, build, backup or upgrade works. A deploy that arrives during one waits for it and says so.

**A run says where it is.** `GET /v1/server/clean` carries the step, the count within it and how long the step has taken. It lives in memory only and goes with the run, so a restarted server never claims to be cleaning still; a client that finds the same last run as before knows it was cut short. Clearing the build cache is one Docker call that answers at the end, so it has a clock and no percentage. Space freed is measured once, at the end: until the cache is cleared too, layers it shares with a removed image are still on the disk.

**The daily run is off until someone turns it on.** An upgrade must not start deleting things on a server that never asked. When on, it runs at 04:00 on the server's clock, and waits up to two hours for a deploy or backup to finish. One schedule, no settings.

**Owner and Admins** (`CleanServer` in [ADR 0030](0030-roles-owner-admin-developer.md)'s matrix). Every run is in the activity feed, except a daily one that found nothing.

**Memory is told apart from disk.** Images and cache cost disk, not memory, and both places say so. The memory breakdown's Docker line opens to:
- each container Crabploy did not make, by name (Developers see a count, not the names);
- the port helpers: Docker runs a small `docker-proxy` for every published port, so a range of 200 ports is 200 programs;
- builds that run now;
- Docker itself.

Disk cache that Linux takes back when needed counts as free, for Docker as for the whole machine.

## Consequences
- ➕ A full disk is fixed from a phone, and rollbacks still work after it.
- ➕ `crabploy server usage` answers "what is using my memory?" without SSH.
- ➖ The build after a manual clean-up is slower: its cache is gone.
- ➖ "In use" numbers are a little lower than in `docker stats`, which counts part of the disk cache.
- ➖ An image used by hand now and then (`docker run` in a cron job) looks unused between runs. That is why other images are never picked for you.
- ➖ The dashboard's size budget goes from 185 to 190 KB ([ADR 0035](0035-web-dashboard-scope-stack-and-cost.md)).

## Alternatives considered
- **`docker system prune` on a timer**: simplest, and removes the images rollbacks need.
- **On by default, or on for new servers only**: fewer full disks, but deleting should be something you asked for, and two defaults are hard to explain.
- **Clean after every deploy**: slows deploys down, and throws away the cache the next one wants.
- **Clean when the disk is nearly full**: surprising timing, right when the server is busy.
- **Offering volumes too**: a volume nobody mounts may be the only copy of a database.
- **Limiting each app's memory**: useful, but another feature. It needs its own setting and a story for apps that hit the limit.
