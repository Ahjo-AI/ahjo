# Host

Host is the part of Ahjo Swarm that looks after the machine Swarm runs on.
It shares out the machine's processor, memory and graphics card among the
jobs that ask for them, shows how the machine is used, and cleans up its
disks. This page says what Host is for and what good looks like, not how
Host works.

## What Host is for

Host makes the machine's resources safely and optimally available and
observable, so that agents, systems and users get the most out of the
hardware.

This machine has a powerful processor and graphics card, and many agents,
services and jobs run on it at once. Host aims for two things: as much
useful work as the machine can hold without being overloaded, and a turn
for every job that can fit. It keeps a record of what happened on the
machine, so that anyone can see how it is used and where it falls short.

## What good looks like

1. **Work starts as soon as there is room for it.** A job says what it
   needs, and Host starts it as soon as that fits. A job that does not fit
   yet never holds up a job that does. A job that could never fit on this
   machine is told so at once, with the numbers.
2. **Every job that can fit gets its turn.** A large job is not passed over
   indefinitely by a stream of smaller ones.
3. **A job's needs come in three kinds.**
   - **Continuous:** what the job holds for as long as it runs. Host keeps
     room for it.
   - **Temporary:** what the job needs only for a while, such as reading a
     large model file while it loads. The job may use it, and Host does not
     keep room for it for the whole run.
   - **Opportunistic:** memory or graphics card that nobody has claimed,
     put to use for caching or local inference until claimed work needs
     it.

   So memory that no job holds is put to use rather than sitting idle.
4. **Work that can make room does, in its own way.** A job that can let go
   of what it holds, such as a loaded model or a batch that saves after
   each item, says so when it starts. When higher-priority work needs the
   room, Host tells the job; the job decides how to save its work and let
   go safely, and comes back when there is room again. Host never stops
   such a job by force. All other running work is allowed to finish.
5. **There is one order.** When there is not room for everything, the
   user's own programs go first, then the jobs of agents in open sessions,
   then work that can wait. There are no modes. The user's one control is
   reserving the graphics card.
6. **Idle time is used.** Work that can wait is started by whoever wants
   it (an agent, a scheduled prompt or a service), waits behind everything
   else, and runs when the machine has room, such as overnight. Host
   decides when work may start; it never starts work of its own.
7. **Memory is shared between WSL and Windows.** WSL's memory limit is a
   ceiling, not a reservation: memory WSL does not use is Windows's to use,
   and the other way round. Host checks free memory on both sides before
   it starts a job, so a large job waits while Unreal needs the memory
   instead of taking it.
8. **Every job is measured.** When a job ends, its caller is told what the
   job held, the most it touched, how long it waited and why, and what
   could not be measured. When a job of a kind Host has measured before
   gives no numbers, Host uses the measured ones.
9. **The record shows where the machine falls short.** Host keeps every
   job, the machine's load by project, session and job, and each project's
   disk use. Programs that run on Windows, such as Unreal, are counted in
   it. From the record Host shows the problems that recur: room that stood
   idle while work waited, jobs whose estimates are far from what they
   used, what waited longest and why, and what was stopped and by which
   guard. Deciding what to change because of them is for agents and the
   user, not for Host.
10. **The pages and the commands explain the machine.** Swarm's
    Processes page shows what is set up to run and what changed, failed or
    restarted; its Machine page shows what the machine is doing now and
    what it did before. The `ahjo`
    command line and its MCP tools answer the same questions and can change
    what runs, so an agent can understand and tune the machine's use as
    well as a person can on the page.
11. **The machine keeps working without anyone acting.** Day to day,
    nobody has to open a page, read a graph or act on a message for things
    to keep running. Each folder that grows belongs to a project, and that
    project sets the rule for what in it may be deleted and when. Host
    deletes by those rules on its own.
12. **Problems are fixed where they start.** When a problem comes back,
    the fix is a change to the rule or the code that caused it, not
    another round of cleanup by hand.
13. **Host has few parts.** Every scheduled job, check and alert is one
    more thing to maintain. Host adds one only when an existing one cannot
    do the work.
14. **The user is asked only when their judgment or action is genuinely
    required.** Everything else goes to the project that owns it.

## Limits

- Host decides when work starts. Running work that has not said it can
  make room keeps what it holds until it ends.
- Graphics workloads can run side by side, but Host cannot guarantee
  compute isolation between them. Reserving the whole card is the way to
  keep it for one use, such as a game.
- Programs the user starts on Windows simply start. Host counts what they
  use and does not stop them.
- The WSL disk grows only when the user decides it should. Until then the
  space inside it is reused, not added to.
- Host deletes only what a project's rule says may go. When those rules do
  not free enough space, the project that owns the folder is told and
  changes its rule; Host does not delete beyond the rules.
- Host shares out the resources of this machine. It is built so that it
  can later share work across more machines.

## What belongs to Host

- **Resources, not the work.** Host makes compute available, coordinates
  competing needs for it, protects the machine and measures use, for
  single jobs and for services that keep running alike. The work belongs
  to the system doing it: media-gen owns media generation, and Host does
  not need to know how it is done. Host records the project, session, kind
  of workload, the resources asked for and used, timing and outcome; it
  does not keep command arguments or private content.
- **Deciding when a job may run** belongs to Host. It is the one place that
  admits work to the processor, memory and graphics card, for every agent
  and service, including media-gen.
- **landmass-host** owns how this machine is set up: what starts at boot,
  and the WSL and Windows settings. Host does not change that setup.
- **Athena's gate** wakes Athena when work across projects has stalled. It
  watches work, not the machine. Host does not add a second way to wake
  agents.
