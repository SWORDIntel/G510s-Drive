# G502 HID-BPF ownership gate — feasibility, not a cutover

> Current state note (2026-12-17): the G510 backend has since moved to the C++ user-session
> service `g510-status.service` (`g510deck-cpp --service`) with
> `G510_SOCKET=/tmp/g510d.sock`; references below to a system-managed `g510-status.service`
> describe the earlier validation configuration.

Status: **synthetic UHID proof only** (2026-12-17). A temporary BPF guard was attached to
an explicitly verified virtual HID device; no BPF program, loader, unit, udev rule or owner
window was installed or run on the physical G502. The legacy `ratbagd.service` and
`g510-g502-deck.service` remain active; `g502d.service` remains disabled. This design must
not replace the fresh owner gate or relax the strict 66.7 ms RGB frame budget as-is.

## Evidence from this host

- The boot mouse is `/sys/class/hidraw/hidraw2/device`, USB interface `:1.0`, HID ID
  `0003:046D:C08B.0003`; the vendor HID++ node is presently `hidraw3`, interface `:1.1`,
  HID ID `0003:046D:C08B.0004`. Both report serial `20A130814742`. These numbers change on
  reconnect: discover by USB interface, HID identity and serial; attach to the current HID ID.
- The running `7.0.14-33-pve` config has `CONFIG_HID_BPF=y`, BPF JIT/syscall and cgroups.
  `libbpf` 1.5.0, a BPF-capable clang and root-owned bpffs are present. `CONFIG_BPF_LSM=y`
  **does not mean BPF LSM is active**: `/sys/kernel/security/lsm` lists no `bpf`.
- Installed `include/linux/hid_bpf.h:135-179` defines `hid_hw_request` and
  `hid_hw_output_report` callbacks. Upstream `hidraw.c` sends `write(2)` via output report
  and falls back to raw `SET_REPORT` on `-ENOSYS`; feature/input setters use raw requests,
  whereas `HIDIOCSOUTPUT` uses the output-report path on this kernel.
  Upstream HID core dispatches both hooks before the underlying driver transfer. The
  callbacks receive the source (`struct file *` for hidraw) and can reject a request.
  A synthetic-only attachment on this PVE kernel exercised these hooks (results below);
  the physical G502's USB path has not been tested.
- The existing `assets/70-logitech-g510.rules:17` grants `uaccess` and `plugdev` write
  permissions to **all** G502 hidraw nodes. The running vendor node has a `john:rw` ACL,
  and the Python legacy writer already holds an open vendor FD. Removing an ACL alone does
  not revoke that FD. The USB device node `/dev/bus/usb/002/006` is root:root 0664 here;
  access through usbfs or privileged driver paths needs a separate audit.
- User-manager unit cgroups are owned by `john`, including their `cgroup.procs`. A BPF
  rule that trusts the cgroup ID of the current **user** `g502d.service` is not a durable
  exclusion boundary against other same-user processes. PID, executable name and a raw
  `struct file *` integer are also unsuitable durable identities (reuse, FD passing).

## Synthetic-only hook test on the running kernel

The retained fixture at `~/.local/state/hax/artifacts/g502-hid-bpf-uhid-2026-12-17/`
created a unique `BUS_VIRTUAL` vendor `F00D`/product `B502` UHID device, verified its
sysfs bus/vendor/product/name/unique serial and `HIDIOCGRAWINFO`, and bound `hid_bpf_ops`
**only to that virtual HID ID**. The BPF guard has two outgoing callbacks and an initially
zero (deny-all) cgroup policy. Its loader never accepts a caller-supplied HID ID or node.
The virtual device and BPF link were destroyed on exit. This is not a G502 trial.

On the successful final run (`run4.log`), pre-attach `write(2)` and `HIDIOCSFEATURE` passed.
While attached, the **same already-open FD** received `EACCES` on `write(2)`,
`HIDIOCSFEATURE`, `HIDIOCSOUTPUT`, and `HIDIOCSINPUT`; a newly opened FD was also denied.
A feature GET returned eight bytes, and an injected input report remained readable through
the old FD. BPF counters showed two raw and three output callback invocations with five
nonzero hidraw sources; `bpf_get_current_cgroup_id()` returned a nonzero cgroup ID. Arming
with a different cgroup ID denied, arming with the observed ID allowed, and disarming
denied again. **Detaching the BPF link restored an unfiltered successful write**—the guard
is fail-open on link loss. These tests do not prove the same behavior on the G502 USB
transport, safe kernel-originated requests, complete bypass resistance or tail latency.

`run1.log` and `run2.log` failed a test-only counter assertion that incorrectly expected
`HIDIOCSOUTPUT` to call the raw hook. It actually calls the output hook; the test was
corrected and passed in `run3.log` and expanded in `run4.log`. The fixture C source,
BPF source/object, generated kernel BTF header, build log, executables and per-run logs
are all retained in that artifact directory. No daemon or pinned BPF link was left running.

## Conditional architecture to evaluate offline

1. A **root-controlled** guard would bind a BPF `hid_bpf_ops` struct-ops link to the
   discovered vendor `:1.1` HID device only. It would implement **both** outgoing
   callbacks and reject unknown sources, malformed report shapes and unauthorized
   output/feature/input `SET_REPORT` paths. An input-event or descriptor-fixup hook is
   unnecessary: preserve normal kernel pointer and F13 handling on both collections.
   The callback must allow ordinary reads only after confirming they cannot send a
   device-changing transfer; do not assume every GET is harmless without tracing it.
2. The guard begins **deny-all**, with a root-owned pinned link and root-only policy map.
   A single atomic map value would carry an armed flag, device generation and authorized
   principal. A dedicated **root-owned system service cgroup** running the Rust process as
   an unprivileged user is a possible principal; a user-manager unit cgroup is not.
   Upstream HID-BPF struct-ops uses `bpf_base_func_proto`, which lists
   `bpf_get_current_cgroup_id` when cgroups and BPF privilege are available; verifier
   acceptance and cgroup lookup were confirmed on the synthetic fixture, but callback
   task context under a root-managed service and reconnect still need proof.
   Credential or cgroup identity cannot safely be inferred solely from the hidraw FD.
3. A root-owned lifecycle controller must verify the guard is attached, deny-all on
   exceptions, and permit a write **only after** both old owners are exactly inactive
   and masked. It must disarm before any permitted unmask/start, on uncertain state,
   loss of the protected owner or guard, and before handoff. Systemd state changes by
   arbitrary user actions are **not** serialized with BPF map changes today: observing
   signals after the change is too late to assert the strict inactive+masked invariant.
   There is no identified atomic systemd-mask/HID-BPF transaction. Without an enforceable
   transition authority or a separately agreed change to the invariant, this step has
   **no safety-equivalence proof** and cannot replace `ownership_ready()`.
4. Close the reconnect gap. The current udev rule grants immediate same-user hidraw
   access on enumeration, before a device-specific link could attach. A possible
   future design would initially deny unguarded vendor-node access and deliver a
   guarded FD to the unprivileged owner only after attachment, but root `ratbagd`,
   pre-existing FDs and direct USB paths still require coverage. Never restrict the
   boot mouse, keyboard evdev or G510 nodes. On unlink, replug, changed serial/HID ID,
   unexpected controller exit or link loss, no HID++ writer may proceed; do not silently
   fall back to the present broad ACL. Restore existing access only after the Rust owner
   stops, state/sector comparisons succeed, and legacy ownership is explicitly restored.

## Root-owned lifecycle proof attempt (read-only, 2026-12-17)

A protected cgroup identity is **possible**, but not sufficient. The existing system
`g510-status.service` runs with `User=john`; its system-managed `cgroup.procs` is root-owned
(0644), unlike the `john`-owned `cgroup.procs` of the current user Python unit. A future
system-managed G502 unit could use `User=john` while remaining in a root-owned cgroup, but
would need explicitly provisioned G510 and owner-socket access. No service was migrated.
The read-only unit-path, cgroup and libbpf evidence is retained as
`lifecycle-readonly-20261217.log` in the synthetic fixture artifact directory.

A conditional controller sequence would be: stage a vendor-interface-only root access
policy; attach a **deny-all** guard to the discovered `:1.1` HID ID; confirm both legacy
units are inactive and masked and their old FDs are closed; start a root-managed,
unprivileged owner; then atomically arm one root-only map value for its verified cgroup.
For normal shutdown, disarm first, stop and join the owner, verify DPI/rate/profile and
all backed-up sectors, and only then unmask/restore legacy writers. On reconnect, keep
the new vendor node inaccessible until a new deny-all guard is attached and validated;
never apply this ACL change to the boot mouse or keyboard evdev endpoints. This is a
**conditional order of operations, not a completed safety proof**.

Two independent counterexamples prevent replacing the current fresh check:

1. `systemd-analyze --user unit-paths` places user-writable
   `~/.config/systemd/user.control`, `/run/user/$UID/systemd/transient` and
   `~/.config/systemd/user` **ahead of** `/etc/systemd/user`. The actual Python unit
   file and its directory are owned by `john`, `Restart=always`, and
   `RefuseManualStart=no`. A system-level `/etc/systemd/user` mask or a root-owned
   BPF map does not block `systemctl --user unmask/start`, a user override/transient
   unit, or a direct restart. If the map is armed, the user unit can become unmasked
   or active between asynchronous notifications while the Rust owner remains allowed
   to write. The BPF hook can deny the Python process by cgroup, but it cannot inspect
   or atomically enforce the separate systemd **inactive-and-masked** condition.
   `Conflicts=`/`RefuseManualStart=` on a system unit also does not govern this
   independent user manager. For example, one RGB request may pass with the policy
   armed just after an unmask but before a manager signal arrives. The existing fresh
   sd-bus gate has a check-to-use race too; a delayed signal/cache is additionally
   stale and is not the required fresh gate.
2. `bpf_link__pin()` increments the link reference count so loader exit alone need
   not detach it (`/usr/include/bpf/libbpf.h:432-456`), but it cannot enforce a
   permanent kernel deny default. The synthetic fixture proved that detaching its
   only link restores successful writes to **already-open** FDs. Upstream
   `hid_bpf_struct_ops.c` binds the link to one `hid_device`; device destruction
   invalidates that attachment, and a replacement HID ID is not protected
   until a new attachment. Restricting new hidraw opens with udev/DAC cannot revoke
   existing FDs, nor does it constrain privileged `ratbagd` or the untested usbfs path.
   A root-only link pin and fail-closed controller reduce accidental detachment but
   do not create an atomic, kernel-enforced exclusion across every link-loss path.

**Result:** no lifecycle protocol using only today's HID-BPF hooks, pinned links,
service masks, ordinary udev permissions and asynchronous systemd signals preserves
both requirements: (a) no unguarded HID++ writer across link loss/replug and
(b) the Rust owner's fresh inactive+masked admission condition on every operation,
without an unbounded manager wait. A genuinely stronger design would first need an
independently enforceable transition authority for the user manager **and** a durable
kernel deny policy even when the HID-BPF link is absent. Neither exists in the present
setup. Treat device-level single-writer enforcement *instead of* exact masked-state
admission as a changed contract requiring explicit operator agreement, not an
implicit equivalence. Leave `ownership_ready()` and the legacy services unchanged.

## Required proof before implementation on the G502

- The isolated UHID fixture established output/raw setter rejection even from an
  **already-open** hidraw FD, cgroup visibility, a working feature GET and unaffected
  synthetic input. Still test the `-ENOSYS` fallback, kernel-originated requests,
  real G502 pointer/F13 paths and USB-specific transfers before deploying a guard.
- Establish a genuinely enforceable inactive+masked transition protocol, including
  direct `systemctl --user unmask/start`, D-Bus activation, manager restart/disconnect,
  service overrides and untrusted same-user processes. Prove link/map lifetime and
  fail-closed reconnection, with no interval of broad user access before attachment.
  Root or host administrators remain a trusted boundary; do not mislabel cooperative
  service masks as a kernel lock.
- Only then measure added hook overhead and tail frame gaps with RAM-only both-zone
  readback under a new bounded reversible owner trial. Keep the G510 daemon's pinned
  `/tmp/g510d.sock`, three dynamic pages and the stable backup/rollback checks. This
  does not solve the separately rejected report-rate setter or untested physical F13.

Kernel references: `include/linux/hid_bpf.h` in installed PVE headers;
https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/hidraw.c ;
https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/hid-core.c ;
https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/bpf/hid_bpf_dispatch.c ;
https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/bpf/hid_bpf_struct_ops.c ;
https://raw.githubusercontent.com/torvalds/linux/master/Documentation/hid/hid-bpf.rst .
The upstream master snapshot may differ from the installed PVE kernel; compile-time
headers alone do not prove the live data path or its performance.
