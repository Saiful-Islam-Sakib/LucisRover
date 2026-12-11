# 0002. WSL 2 as the first Linux-partition backend

Status: accepted

## Context
Windows has no in-box ext4/Btrfs/XFS driver. Options were WSL 2 `wsl --mount`, a userspace
library (e.g. lwext4) or third-party kernel drivers.

## Decision
Use `wsl --mount --bare` through the elevated helper, then mount the exact partition read-only
inside a normal distribution and expose it at `\\wsl.localhost\<distro>\mnt\lucis-rover\...`.
Read-write is an explicit per-mount choice after a warning. A userspace backend stays a research
spike; third-party drivers are only detected.

## Consequences
Needs administrator rights and WSL 2, attaches whole disks, and cannot cover a Linux partition
on the Windows system disk. Mount records survive restarts with explicit "unknown" states; disk
identity (PnP ID, serial, offsets) is rechecked before every delayed action.