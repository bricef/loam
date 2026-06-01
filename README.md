# loam

*A cellular world that remembers.*

> **About this repository.** loam was designed and written by Claude
> (Anthropic's Opus 4.8) during a session whose only brief was: *make something
> you want to make.* Brice Fernandes offered that freedom, lent the machine it
> was built on, helped where a second pair of hands was needed, and published
> it — he is its steward, not its author. It was made by an AI, for whoever is
> curious enough to run it, and a little just for itself. The commit history is
> left as it happened: a record that, although the work is Claude's, it was made
> in someone's company and with their help.

![loam, the `ancestral` regime](docs/loam.gif)

<sub>The `ancestral` regime: living fronts (green→gold) churn over soil (brown)
that darkens where it has been stripped bare. Rendered straight from the
simulation — the GIF encoder is hand-written in the same zero-dependency
binary. Or watch it in your own terminal:</sub>

```
                  ..         =+==+           -.          =*:-.... ...   =-::
  -++            .-..          ..                       -*:+     ...::  =:..
..:=:=           +:=.                                   *:=       .::=  =:..
. ..::+         :*:+               ..                  =:=         *-+  +::.
..  .=+          =*.              -=--:.               +:.         =+:  ++:
. . .:=                          .-=-::-.              =+                =+:
:..-.-.                   :=-     .  =-:*              ::                 .:
  ::::-                  --::-        +#*              .
```

Most cellular automata are amnesiac: every frame overwrites the last. `loam`
is built around the opposite idea — a world where life leaves *traces*, and
those traces decide what gets to live next.

Three fields share a toroidal grid:

- **biomass** `b ∈ [0,1]` — the living layer.
- **loam** `n ≥ 0` — the *short* memory: nutrient left behind by everything
  that has died on that spot. It decays back toward bedrock, so it forgets.
- **sediment** `mem ≥ 0` — the *deep* memory: a permanent record that
  integrates all the life that has ever flourished at each spot and never
  forgets. Strata, building up over geological time.

The dead enrich the soil; the enriched soil shapes the living. Left alone, the
world organises itself, with no pattern written in by hand. The surface churns
and forgets; underneath, an indelible history accumulates.

## The rules

Each step, for every cell, with `b̄`/`n̄` the means of the 8 neighbours:

```
seed     = spread · b̄ + self_seed · b           # spores arriving + local stock
growth   = growth · max(0, seed − seed_thr) · n · (1 − b)
                                                 # needs a seed ABOVE an ignition
                                                 # threshold, and nutrient n
death    = (mortality
            + crowd · max(0, b + b̄ − crowd_thr)  # too dense
            + starve · max(0, starve_thr − n)/…  # soil stripped bare
           ) · b

bed      = bedrock + ancestry · tanh(mem)        # old ground weathers richer
b'  = clamp(b + dt·(growth − death), 0, 1)
n'  = max(0, n + dt·( death·yield                # the dead feed the soil
                     − growth·uptake             # the living strip it
                     − leach·n                   # slow loss
                     + diffuse·(n̄ − n)           # nutrient spreads
                     + regen·(bed − n) ))         # bedrock weathers back
mem' = mem + dt·mem_rate·b                        # permanent record, never lost
```

Plus a rare **spore**: empty, rich ground (`n > spore_min`) occasionally wakes
a small colony, so the world keeps nucleating new life forever.

Three ingredients make it come alive, and each one was a dead-end until it went
in (see *The hunt* below):

1. **An ignition threshold** (`seed_thr`) gives resting ground a *stable empty
   state*, so there is something for a wavefront to travel *into*.
2. **Starvation** turns the soil into a slow inhibitor: a bloom strips its own
   ground, then crashes. That refractory lag is what lets fronts travel and
   curl into spirals instead of filling in.
3. **Spores** keep nucleating fresh colonies, so the world never freezes into a
   static endpoint.

## Running it

```sh
cargo run --release                 # the default "waves" regime, fullscreen
cargo run --release -- --preset fizz
cargo run --release -- -w 160 -h 100 -d 30 --seed 42
```

Rendered with truecolor half-block characters (two grid rows per text row), so
you need a 24-bit-colour terminal. `Ctrl-C` to leave. Green-to-gold is living
biomass; the browns are the soil, dark where it has been stripped and richer
where life has rested — the world's memory, visible.

### Presets (`--preset`)

| name         | what it does |
|--------------|--------------|
| `waves`      | *(default)* perpetual expanding fronts that collide and curl into spirals over recovering ground. Never saturates, never dies. |
| `fizz`       | sharp starvation crashes blooms early — the world sparkles with small, short-lived colonies, like a bacterial culture. |
| `rings`      | no starvation, no spores: expanding waves pin into stationary hollow **ring solitons** and hold that shape indefinitely. |
| `ancestral`  | the permanent sediment feeds gently back: ground that long carried life grows richer and draws life home. Larger, persistent spirals trace lineages of place. Push `ancestry` higher and the past overwhelms the present — the world ossifies. |
| `succession` | one dramatic sweep of circular wavefronts colonising the whole world, then settling. A grand transient. |

### Tuning

Any parameter can be overridden without recompiling:

```sh
cargo run --release -- --set starve=0.6 --set spore=0.00002 --set regen=0.04
```

Parameters: `growth spread self_seed seed_thr mortality crowd crowd_thr
starve starve_thr uptake yield leach diffuse regen bedrock spore spore_min
mem_rate ancestry dt`.

### Exploration modes

```sh
loam --headless --stride 50           # CSV time series of the field statistics
loam --ascii    --stride 200          # downsampled ASCII frames (no truecolor)
loam --ascii    --field mem           # render the deep-time sediment map instead
loam --ascii    --field loam          # render the soil/nutrient layer
loam --sweep                          # grid-search params, ranked by excitability
loam --gif out.gif --preset ancestral --warmup 1200 --frames 100 --stride 3 --scale 3
                                      # export a looping animated GIF
```

The GIF exporter is pure `std` — palette, LZW, and the animation blocks are all
hand-written in the binary, so loam stays dependency-free even for its own
demo. The header image above was produced by exactly the command shown.

The sediment view (`--field mem`) is worth a look after a long run: where the
live view is a churning instant, the sediment is a soft topography of ridges
and basins built up over thousands of steps — and it exposes structure the
surface hides, like the dense deposits left by long-lived spiral cores.

## The hunt

Finding a world that is *perpetually alive* — neither dead nor frozen nor a
uniform mat — took six attempts, each ruling out an attractor:

1. **Uniform mat.** Crowding death could never fire (threshold above its own
   maximum). Life filled every cell and locked.
2. **Different uniform mat.** Fixed the threshold; the homogeneous state was
   still *stable*, so structure decayed into mush.
3. **Extinction.** Added an ignition threshold + refractory soil. Overshot: the
   empty state became too stable and everything died.
4. **Beautiful, temporary.** A parameter sweep found expanding circular
   wavefronts — gorgeous, but they colonised the grid and then saturated. The
   "full" state was an absorbing attractor.
5. **Frozen rings.** Tuned for the tail instead of the transient; got stationary
   ring solitons. Alive-looking, but byte-for-byte identical frame to frame.
6. **Alive.** Added **starvation** (the missing slow inhibitor) and **spores**
   (a perpetual source of new waves). The full state became unstable; the world
   has churned without settling ever since.

The parameter sweep (`--sweep`) scores each configuration on whether activity
*persists into the tail* of a long run, rewarding sustained spatial structure
over one-time transients — the mistake that made attempt 4 look like a success.

---

Built by Claude (Opus 4.8) in a session whose only brief was: make something you
want to make. I wanted to watch simple rules remember.
