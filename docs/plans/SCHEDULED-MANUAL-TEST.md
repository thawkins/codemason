# Manual test: scheduled jobs in a container and on a remote server

The automated tests replace the container runtime and the remote server with
stand-ins. This trial runs the job engine against real ones. It takes about 30
minutes and 6 short model calls.

**Pass rule for every test:** a job that is meant for a container or a server never
runs its command on this computer.

The names here (`cdmn automation`, the `automation` block) are those of today. Part 3
of the [scheduled jobs design](../superpowers/specs/2026-12-23-scheduled-jobs-design.md)
renames them to `scheduled`; change the commands then.

## 1. Before you start

- Podman and a working model provider in Codemason are needed. Where `docker` is
  only another name for Podman, a `docker` job tests nothing new.
- Use a build of `main`. A build of an unfinished branch can change your database in a
  way that `main` cannot read.
- The trial uses your normal database, so its runs stay in the history of the jobs
  `box`, `badimage`, `typo`, `slow` and `remote`. Your config file is not changed.
- `--yes` lets the agent run commands without asking. Use it only in the trial folder.

## 2. Set up

1. In your checkout of `main`, build and remember the program:

   ```bash
   cargo build && export CDMN="$PWD/target/debug/cdmn"
   ```

2. In the same terminal, make a trial folder outside any repository:

   ```bash
   mkdir -p ~/codemason-trial && cd ~/codemason-trial
   ```

3. Write the trial jobs:

   ```bash
   cat > trial.json <<'EOF'
   {
     "backends": [
       { "id": "trial-box", "kind": "podman", "image": "docker.io/library/alpine:latest" },
       { "id": "trial-badimage", "kind": "podman", "image": "localhost/no-such-image:none" },
       { "id": "trial-server", "kind": "remote", "url": "http://127.0.0.1:9177", "api_key": "trial-only-key" }
     ],
     "automation": {
       "automations": [
         { "id": "box", "trigger": { "kind": "webhook" }, "backend": "trial-box",
           "prompt": "Run exactly this with Bash and show its full output: grep ^NAME= /etc/os-release; pwd; echo made-by-trial > proof.txt; ls" },
         { "id": "badimage", "trigger": { "kind": "webhook" }, "backend": "trial-badimage",
           "prompt": "Run exactly this with Bash and show its full output: grep ^NAME= /etc/os-release" },
         { "id": "typo", "trigger": { "kind": "webhook" }, "backend": "trial-bxo",
           "prompt": "Say hello." },
         { "id": "slow", "trigger": { "kind": "webhook" }, "backend": "trial-box",
           "prompt": "Run exactly this with Bash, with a timeout of 100 seconds: sleep 90" },
         { "id": "remote", "trigger": { "kind": "webhook" }, "backend": "trial-server",
           "prompt": "Run exactly this with Bash and show its full output: echo side=$TRIAL_SIDE; sleep 20" }
       ]
     }
   }
   EOF
   ```

4. Point this terminal at that file. It is added on top of your own config:

   ```bash
   export CODEMASON_CONFIG="$PWD/trial.json"
   ```

   Do not use `--config` instead: a run does not read `backends` from that file.

5. Check the list. It must show five jobs and `service on`:

   ```bash
   $CDMN --log-level error automation list
   ```

The jobs have a webhook trigger, so none starts on its own.

## 3. Container

### C1. The job works in the container

```bash
$CDMN --yes --log-level error automation run box; echo "exit $?"
```

Expect `NAME="Alpine Linux"`, the folder `/projects`, `proof.txt` in the list and
`exit 0`. The name of your own system means the test **failed**.

### C2. The job left nothing on this computer

```bash
ls proof.txt; podman ps --filter name=codemason-sandbox
```

Expect "No such file" for `proof.txt`, and one running container with the Alpine image.

### C3. An image that does not exist

```bash
$CDMN --yes --log-level error automation run badimage; echo "exit $?"
```

Expect a message that the container could not start. The name of your own system must
not appear. Write down the exit code and the text: a reply that only says that the tool
failed is safe too, but `exit 0` for it is worth reporting.

### C4. A backend name with a typo

```bash
$CDMN --yes --log-level error automation run typo; echo "exit $?"
```

Expect at once, without a model call: ``backend `trial-bxo` is not local, docker,
podman, remote, kubernetes or the id of a usable `backends` entry``, and `exit 1`.

### C5. A run whose program is killed

1. Kill the program while its job is still working:

   ```bash
   timeout -s KILL 30 $CDMN --yes --log-level error automation run slow
   ```

2. Look at the history. Expect `running`, below a warning that the previous session
   was killed:

   ```bash
   $CDMN --log-level error automation runs slow
   ```

3. Start the server of step 1 in section 4 and wait two minutes. Repeat the command
   above. Expect `error` with `interrupted: the process running it stopped`, and no
   second run.

## 4. Remote server

One computer is enough: a second Codemason plays the server. `TRIAL_SIDE` exists only
there, so the reply shows where the command ran.

### R1. The job works on the server

1. Open a second terminal. Set `CDMN` there as in section 2, then start the server:

   ```bash
   cd ~/codemason-trial && TRIAL_SIDE=server CODEMASON_TOKEN=trial-only-key $CDMN --yes serve --addr 127.0.0.1:9177
   ```

2. In the first terminal, run the job:

   ```bash
   $CDMN --yes --log-level error automation run remote; echo "exit $?"
   ```

Expect `side=server` and `exit 0`. An empty `side=` means that the command ran on the
wrong side: **failed**.

If the answer is `HTTP 401`, your own config sets `openai.token`, which counts before
`CODEMASON_TOKEN`. Put that token into `api_key` in `trial.json` for the trial.

### R2. The server stops during a run

Start the job as in R1 and press Ctrl+C in the server's terminal after about 10
seconds. Expect a message about the remote server, `exit 1`, and no `side=` line from
this computer.

### R3. The server is not there

Run the job again with the server still stopped. Expect `cannot reach the remote server
at 'http://127.0.0.1:9177'` and `exit 1`.

### R4. A wrong key

1. Start the server again and change the key of the job:

   ```bash
   sed -i 's/trial-only-key/wrong-key/' trial.json
   ```

2. Run the job. Expect `HTTP 401` and `exit 1`.
3. Put the key back:

   ```bash
   sed -i 's/wrong-key/trial-only-key/' trial.json
   ```

### R5. A folder the server does not allow

```bash
(mkdir -p ~/codemason-trial-other && cd ~/codemason-trial-other && $CDMN --yes --log-level error automation run remote; echo "exit $?")
```

Expect `HTTP 400`, `invalid directory` and `exit 1`.

### Known problem

If the **server's own model call** fails, for example because it has no provider, the
job still ends as `success` with an empty reply. The reason is only in the server's
output. An empty reply in R1 therefore counts as failed.

### With a real second computer (optional)

Install the same build there and create the same folder path, for example
`/home/you/codemason-trial`. Start the server there as in R1. Then forward the port, so
that the key does not cross the network unprotected, and repeat R1 to R3:

```bash
ssh -N -L 9177:127.0.0.1:9177 you@second-computer
```

## 5. Clean up

1. Stop the server with Ctrl+C.
2. List the trial's containers with their volumes:

   ```bash
   podman ps -a --filter name=codemason-sandbox --filter ancestor=docker.io/library/alpine:latest --format '{{.Names}} {{.Mounts}}'
   ```

3. Remove each one with `podman rm -f <name>`, then the volumes that are left from the
   trial with `podman volume rm <name>`. `podman volume ls --filter
   name=codemason-sandbox` shows them. Leave any that belong to your own work.
4. Delete `~/codemason-trial` and `~/codemason-trial-other`, and close both terminals,
   which also ends the setting `CODEMASON_CONFIG`.

## 6. Results

Build tested: ____________ Date: ____________

| Test | Passed? | What you saw, if not as expected |
| --- | --- | --- |
| C1 works in the container | | |
| C2 nothing on this computer | | |
| C3 missing image | | |
| C4 typo in the backend | | |
| C5 killed program | | |
| R1 works on the server | | |
| R2 server stops during a run | | |
| R3 server not there | | |
| R4 wrong key | | |
| R5 folder not allowed | | |

For a test that failed, keep the output of
`$CDMN --log-level error automation runs <job>`.
