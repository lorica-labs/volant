# SPDX-License-Identifier: GPL-3.0-or-later
"""Run ansible-core's integration targets under the reference and under Volant.

Each target runs the way `ansible-test integration` runs it (`command_integration_role` and
`command_integration_script` in ansible-core 2.22): a role target as a one-play playbook on
`testhost` with `ansible_connection=local`, a script target as its `runme.sh`. Each run gets a
container of its own, from the image ansible-test uses, as root and with systemd as its init. The
container holds a copy of ansible-core's source, so a target that writes there or changes the
machine disturbs no other. ansible-test's environment, its `virtualenv.sh`, its constraints file and
its test collections come from that source; its coverage and JUnit reports are left out.

The reference is that source, run by the image's Python. Volant runs as the `ansible-*` program names
`volant shims install` links, first on `PATH`, and its helper uses the same Python and source.

`skip_reason` names the targets this does not run, and why.

One line per target. The run fails on a target that passes under the reference and fails under
Volant, unless the known file lists it with the issue that tracks it, and on a listed target that
now passes, so the list loses it.

VOLANT and AGENT are the two binaries, the agent as the static one Volant sends to a host.

Usage: integration_targets.py ANSIBLE_SRC WORK VOLANT AGENT KNOWN
                              [--only NAME ...] [--jobs N] [-v]
"""

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys

PYTHON = "3.14"
TIMEOUT = 20 * 60
ENGINES = ("reference", "volant")

ROOT = "/root/ansible"
INTEGRATION = ROOT + "/test/integration"
# Where ansible-test puts it: `entry_points` finds the source from it.
OUTPUT = ROOT + "/test/results/.tmp/output_dir"
INJECTOR = ROOT + "/test/lib/ansible_test/_util/target/injector"
SHIMS = "/opt/volant/shims"
PYTHON_DIR = "/opt/python"

# Targets that need a host this runner does not have, by alias.
UNMET = {
    "needs/ssh": "needs an ssh target",
    "needs/httptester": "needs ansible-test's HTTP test server",
    "needs/privileged": "needs a privileged container",
    "cloud/": "needs a cloud",
    "network/": "needs a network device",
    "windows": "needs a Windows host",
    "disabled": "disabled in ansible-core",
    "unsupported": "unsupported in ansible-core",
    "unstable": "unstable in ansible-core",
    "hidden": "runs only as a dependency of other targets",
}
# Targets of a deliberate difference, listed in the compatibility page's known gaps.
DIFFERENT = ("ansiballz_debugging", "module-serialization-profiles",
             "old_style_vars_plugins", "stacktrace_dump")
# Targets that need another image than the default one: they do nothing on its Ubuntu, or need a
# program it does not have (`rsync` for `apt`, `ip` for `gathering_facts`, `file` for `stat`).
IMAGES = {"apt": "ubuntu", "gathering_facts": "ubuntu", "stat": "ubuntu", "dnf": "fedora",
          "dnf-latest": "fedora", "dnf-oldest": "fedora", "rpm_key": "fedora",
          "yum_repository": "fedora"}
# What a target finds on the machines of ansible-core's CI and not in a new container: a package an
# earlier target installs, a line in `/etc/fstab`, the bus `hostnamectl` talks to and a
# `/etc/hostname` that Docker does not mount.
PREPARE = {
    "dnf-oldest": "dnf install -y python3-libdnf5",
    "hostname": "apt-get update && apt-get install -y dbus && umount /etc/hostname",
    "mount_facts": "echo 'tmpfs /tmp tmpfs defaults 0 0' >> /etc/fstab",
}

# Waits for the cgroup file system to be writable, which systemd needs and only a privileged
# container can arrange, then starts the image's init.
INIT = "until [ -w /sys/fs/cgroup/cgroup.procs ]; do sleep 0.1; done; exec /sbin/init"

# What ansible-test prepares in its container: the source without its git history, a `python` that
# runs the chosen interpreter, the services a package starts, pip outside a virtual environment, and
# an ssh key that opens a session on the container itself.
SETUP = """
set -eu
systemctl is-system-running --wait >/dev/null || true
cp -R --preserve=mode,links,timestamps /src %(root)s
rm -rf %(root)s/.git /usr/sbin/policy-rc.d /usr/lib/python%(version)s/EXTERNALLY-MANAGED \
  /usr/lib64/python%(version)s/EXTERNALLY-MANAGED
mkdir -p %(python_dir)s %(shims)s
printf '#!/bin/sh\\nexec /usr/bin/python%(version)s "$@"\\n' > %(python_dir)s/python
chmod 755 %(python_dir)s/python
sed -i '1s|.*|#!/usr/bin/env python|' %(injector)s/python.py
chmod 755 %(injector)s/python.py
mkdir -p %(output)s
mkdir -m 0700 -p /root/.ssh
ssh-keygen -q -t rsa -N '' -f /root/.ssh/id_rsa
cp /root/.ssh/id_rsa.pub /root/.ssh/authorized_keys
for key in /etc/ssh/ssh_host_*_key.pub; do echo "localhost $(cat "$key")"; done > /root/.ssh/known_hosts
cp %(root)s/test/lib/ansible_test/_data/ansible.cfg %(integration)s/ansible-test.cfg
printf '%%s\\n' "$1" > %(integration)s/inventory
if [ -x /opt/volant/volant ]; then /opt/volant/volant shims install --dir %(shims)s >/dev/null; fi
""" % {"root": ROOT, "output": OUTPUT, "injector": INJECTOR, "version": PYTHON,
       "python_dir": PYTHON_DIR, "integration": INTEGRATION, "shims": SHIMS}

INVENTORY = ("[testgroup]\ntesthost ansible_connection=local ansible_pipelining=yes "
             "ansible_python_interpreter=/usr/bin/python%s" % PYTHON)


def aliases(targets, name):
    """The target's aliases, comments and blank lines left out."""
    path = os.path.join(targets, name, "aliases")
    if not os.path.exists(path):
        return []
    with open(path) as handle:
        return [line.split("#")[0].strip() for line in handle if line.split("#")[0].strip()]


def kind_of(targets, name):
    """`script` or `role`, or None for a directory that is neither."""
    if os.path.exists(os.path.join(targets, name, "runme.sh")):
        return "script"
    if os.path.exists(os.path.join(targets, name, "tasks", "main.yml")):
        return "role"
    return None


def skip_reason(name, names):
    """Why this run leaves the target out, or None to run it. The rules on a target's name are
    ansible-test's own (`IntegrationTarget`)."""
    if name in DIFFERENT:
        return "a deliberate difference"
    if name == "ansible-test" or name.startswith("ansible-test-"):
        # It runs `ansible-test`, which Volant does not replace, and which starts the ansible-core
        # of its own source: both engines would run the same programs.
        return "tests ansible-test itself"
    if name.startswith("win_"):
        return UNMET["windows"]
    if name.startswith(("setup_", "prepare_")):
        return UNMET["hidden"]
    for alias, reason in UNMET.items():
        if any(n == alias.rstrip("/") or n.startswith(alias.rstrip("/") + "/") for n in names):
            return reason
    return None


def images(src):
    """The names and references of ansible-test's images, from its own list."""
    found = {}
    with open(os.path.join(src, "test/lib/ansible_test/_data/completion/docker.txt")) as handle:
        for line in handle:
            name, *pairs = line.split()
            values = dict(pair.split("=", 1) for pair in pairs)
            if values.get("context", "ansible-core") == "ansible-core":
                found[name] = values["image"]
                if "alias" in values:
                    found[values["alias"]] = values["image"]
    return found


def version(src):
    """The version of ansible-core's source."""
    with open(os.path.join(src, "lib/ansible/release.py")) as handle:
        return re.search(r"^__version__ = '(.+)'$", handle.read(), re.M).group(1)


def environment(src, name, names, kind, engine):
    """ansible-test's `ansible_environment`, `integration_environment` and
    `get_python_injector_env`, with the reference's programs behind Volant's own."""
    cwd = "%s/targets/%s" % (INTEGRATION, name) if kind == "script" else INTEGRATION
    path = [INJECTOR, PYTHON_DIR]
    path += [SHIMS] if engine == "volant" else []
    path += [ROOT + "/bin", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"]
    env = {
        "LC_ALL": "en_US.UTF-8",
        "PATH": ":".join(path),
        "PYTHONPATH": ROOT + "/lib",
        "PAGER": "/bin/cat",
        "ANSIBLE_CONFIG": INTEGRATION + "/ansible-test.cfg",
        "ANSIBLE_DEPRECATION_WARNINGS": "false",
        "ANSIBLE_DEVEL_WARNING": "false",
        "ANSIBLE_FORCE_COLOR": "false",
        "ANSIBLE_FORCE_HANDLERS": "true",
        "ANSIBLE_HOST_KEY_CHECKING": "false",
        "ANSIBLE_HOST_PATTERN_MISMATCH": "error",
        "ANSIBLE_INVENTORY": "/dev/null",
        "ANSIBLE_INVENTORY_PLUGIN_EXTS": ".yaml, .yml, .json, .winrm, .networking",
        "ANSIBLE_LIBRARY": "/dev/null",
        "ANSIBLE_PLAYBOOK_DIR": cwd,
        "ANSIBLE_PYTHON_INTERPRETER": "/set/ansible_python_interpreter/in/inventory",
        "ANSIBLE_PYTHON_MODULE_RLIMIT_NOFILE": "1024",
        "ANSIBLE_RETRY_FILES_ENABLED": "false",
        "ANSIBLE_TEST_ANSIBLE_LIB_ROOT": ROOT + "/lib/ansible",
        "ANSIBLE_TEST_ANSIBLE_VERSION": version(src),
        "ANSIBLE_TEST_CI": "",
        "ANSIBLE_TEST_COVERAGE": "",
        "ANSIBLE_TEST_PYTHON_INTERPRETER": "/usr/bin/python" + PYTHON,
        "ANSIBLE_TEST_PYTHON_VERSION": PYTHON,
        "ANSIBLE_WORKER_SHUTDOWN_POLL_COUNT": "100",
        "ANSIBLE_WORKER_SHUTDOWN_POLL_DELAY": "0.1",
        "INVENTORY_PATH": INTEGRATION + "/inventory",
        "JUNIT_OUTPUT_DIR": ROOT + "/test/results/junit",
        "JUNIT_REPLACE_OUT_OF_TREE_PATH": "out-of-tree:",
        "JUNIT_TASK_RELATIVE_PATH": ROOT,
        "OUTPUT_DIR": OUTPUT,
    }
    if kind == "role":
        env["ANSIBLE_ROLES_PATH"] = INTEGRATION + "/targets"
    if engine == "volant":
        # By name, like the `#!/usr/bin/env python` of the reference's programs: a target that
        # activates a virtual environment puts its own first.
        env["VOLANT_PYTHON"] = "python"
    roots = collection_roots(os.path.join(src, "test/integration/targets"), name)
    if roots:
        env["ANSIBLE_COLLECTIONS_PATH"] = ":".join(
            "%s/targets/%s" % (INTEGRATION, root) for root in roots)
    for alias in names:
        if alias.startswith("env/set/"):
            key, value = alias[len("env/set/"):].split("/", 1)
            env[key] = value
    return env


def collection_roots(targets, name):
    """The targets, among this one and those it depends on, that hold a collection of their own
    (`get_collection_roots_needed`). A dependency is a `needs/target` or `setup` alias, or a role of
    `meta/main.yml`."""
    seen, queue = set(), [name]
    while queue:
        target = queue.pop()
        if target in seen or not os.path.isdir(os.path.join(targets, target)):
            continue
        seen.add(target)
        queue += [n.split("/", 2)[2] for n in aliases(targets, target)
                  if n.startswith(("needs/target/", "setup/once/", "setup/always/"))]
        meta = os.path.join(targets, target, "meta", "main.yml")
        if os.path.exists(meta):
            with open(meta) as handle:
                words = handle.read().replace("role:", " ").split()
            queue += [word.strip("'\"") for word in words]
    return sorted(t for t in seen if os.path.isdir(os.path.join(
        targets, t, "ansible_collections", "ansible_test", t.replace("-", "_"))))


def commands(targets, name, names, kind, verbose):
    """The commands one target runs: its setup targets, then itself. Each is the text of a playbook
    for a role, or None for `runme.sh`, with its directory and its command."""
    flags = ["-" + "v" * verbose] if verbose else []
    setups = [n.split("/", 2)[2] for n in names if n.startswith(("setup/once/", "setup/always/"))]
    for target in setups + [name]:
        if kind_of(targets, target) == "script":
            yield None, "%s/targets/%s" % (INTEGRATION, target), ["./runme.sh"] + flags
            continue
        play = {"hosts": "testhost", "gather_facts": "gather_facts/no" not in aliases(targets, target),
                "vars": {"output_dir": OUTPUT}, "roles": [target]}
        playbook = "%s-play.yml" % target
        yield (json.dumps([play], indent=4, sort_keys=True), INTEGRATION,
               ["ansible-playbook", playbook, "-i", "inventory"] + flags)


def start(container, name, image, src, binaries, engine, names, log):
    """Start the container and prepare it. The options are those of ansible-test's
    `get_docker_init_config`."""
    options = ["--cgroupns", "private", "--tmpfs", "/tmp:exec", "--tmpfs", "/run:exec",
               "--tmpfs", "/run/lock", "-v", os.path.realpath(src) + ":/src:ro"]
    if "skip/docker" in names:
        # ansible-core runs these in virtual machines: they mount file systems, change the host
        # name or load firewall rules.
        options += ["--cap-add", "SYS_ADMIN", "--cap-add", "NET_ADMIN",
                    "--security-opt", "apparmor=unconfined"]
    if engine == "volant":
        # Twice the agent: under one name for the host Volant runs on, under the other for a host it
        # is sent to.
        volant, agent = map(os.path.realpath, binaries)
        for path, program in ((volant, "volant"), (agent, "volant-agent"),
                              (agent, os.path.basename(agent))):
            options += ["-v", "%s:/opt/volant/%s:ro" % (path, program)]

    def docker(*args):
        return subprocess.run(["docker", *args], check=True, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=log, timeout=120, text=True).stdout.strip()

    docker("run", "-d", "--name", container, *options, image, "sh", "-c", INIT)
    pid = docker("inspect", "--format", "{{.State.Pid}}", container)
    docker("run", "--rm", "--pid", "host", "--privileged", image, "nsenter", "-t", pid, "-m", "-p",
           "mount", "-o", "remount,rw", "/sys/fs/cgroup/")
    docker("exec", container, "sh", "-c", SETUP, "sh", INVENTORY)
    if name in PREPARE:
        docker("exec", container, "sh", "-c", PREPARE[name])


def run_one(src, work, engine, binaries, name, names, kind, image, verbose, keep):
    """Pass, fail or timeout for one target under one engine, with the log beside it."""
    targets = os.path.join(src, "test/integration/targets")
    container = "volant-it-%s-%s-%d" % (engine, name, os.getpid())
    env = [arg for key, value in environment(src, name, names, kind, engine).items()
           for arg in ("-e", "%s=%s" % (key, value))]
    with open(os.path.join(work, engine, "logs", name + ".log"), "w") as log:
        try:
            start(container, name, image, src, binaries, engine, names, log)
            for playbook, cwd, cmd in commands(targets, name, names, kind, verbose):
                prepare = "rm -rf %s && mkdir %s" % (OUTPUT, OUTPUT)
                if playbook:
                    prepare += " && cat > %s/%s" % (INTEGRATION, cmd[1])
                subprocess.run(["docker", "exec", "-i", container, "sh", "-c", prepare], check=True,
                               input=playbook or "", stdout=log, stderr=log, text=True, timeout=120)
                done = subprocess.run(["docker", "exec", "-w", cwd, *env, container, *cmd],
                                      stdin=subprocess.DEVNULL, stdout=log,
                                      stderr=subprocess.STDOUT, timeout=TIMEOUT)
                if done.returncode != 0:
                    return "fail"
            return "pass"
        except subprocess.TimeoutExpired:
            return "timeout"
        except subprocess.CalledProcessError as error:
            log.write("the container did not start: %s\n" % error)
            return "broken"
        finally:
            if keep:
                subprocess.run(["docker", "cp", "%s:%s" % (container, OUTPUT),
                                os.path.join(work, engine, "output", name)], stdout=log, stderr=log)
            subprocess.run(["docker", "rm", "-f", container], stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("src")
    parser.add_argument("work")
    parser.add_argument("volant")
    parser.add_argument("agent")
    parser.add_argument("known")
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    parser.add_argument("-v", "--verbose", action="count", default=0)
    args = parser.parse_args()

    shutil.rmtree(args.work, ignore_errors=True)
    for engine in ENGINES:
        os.makedirs(os.path.join(args.work, engine, "logs"))
        os.makedirs(os.path.join(args.work, engine, "output"))

    targets = os.path.join(args.src, "test/integration/targets")
    known_images = images(args.src)
    plan, skipped = [], {}
    for name in sorted(os.listdir(targets)):
        if args.only and name not in args.only or kind_of(targets, name) is None:
            continue
        names = aliases(targets, name)
        reason = skip_reason(name, names)
        if reason:
            skipped.setdefault(reason, []).append(name)
            continue
        image = known_images[IMAGES.get(name, "default")]
        plan.append((name, names, kind_of(targets, name), image))

    known = {}
    with open(args.known) as handle:
        for line in handle:
            name, _, issue = line.partition("#")
            if name.strip():
                known[name.strip()] = issue.strip()

    # Pulled once, before the containers that use them start side by side.
    for image in sorted({image for *_, image in plan}):
        subprocess.run(["docker", "pull", "-q", image], check=True)

    results = {}
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        futures = {
            pool.submit(run_one, args.src, args.work, engine, (args.volant, args.agent), name,
                        names, kind, image, args.verbose, bool(args.only)): (name, engine)
            for name, names, kind, image in plan for engine in ENGINES
        }
        for future in concurrent.futures.as_completed(futures):
            results[futures[future]] = future.result()

    new, fixed, counts = [], [], {"both": 0, "differ": 0, "reference fails": 0}
    broken = sorted({name for (name, _), result in results.items() if result == "broken"})
    for name, *_ in plan:
        ref, vol = results[name, "reference"], results[name, "volant"]
        if ref != "pass":
            verdict = "reference fails"
        elif vol == "pass":
            verdict = "both"
        else:
            verdict = "differ"
        counts[verdict] += 1
        note = ""
        if verdict == "differ" and name not in known:
            new.append(name)
            note = "  NEW"
        elif verdict == "differ":
            note = "  #" + known[name]
        elif verdict == "both" and name in known:
            fixed.append(name)
            note = "  FIXED, drop it from the known file"
        print("%-40s reference=%-7s volant=%-7s%s" % (name, ref, vol, note))
    for reason, left_out in sorted(skipped.items()):
        print("not run, %s: %s" % (reason, ", ".join(left_out)))
    print("%d targets: %d pass under both, %d differ, %d fail under the reference"
          % (len(plan), counts["both"], counts["differ"], counts["reference fails"]))
    print("logs: %s/<engine>/logs/<target>.log" % args.work)
    if new or fixed or broken:
        print("container that did not start: %s" % (", ".join(broken) or "none"))
        print("new differences: %s" % (", ".join(new) or "none"))
        print("listed but passing: %s" % (", ".join(fixed) or "none"))
        sys.exit(1)


if __name__ == "__main__":
    main()
