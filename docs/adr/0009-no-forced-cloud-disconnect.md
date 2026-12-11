# 0009. No forced disconnect of writable cloud drives

Status: accepted (user decision)

## Context
rclone has no public writer barrier and cancels cache uploads on shutdown; WinFsp does not
implement volume locking. A forced disconnect could lose pending uploads without any signal.

## Decision
There is no Force disconnect. Writable or uncertain drives keep their process and cache and
pause normal close with an explanation; only verified read-only drives are stopped gracefully.

## Consequences
Users may need to wait or close programs themselves; data is never silently discarded.