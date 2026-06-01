//! Loam — a cellular world that remembers.
//!
//! Two coupled fields live on a toroidal grid:
//!   * biomass `b` in [0,1] — the living layer.
//!   * loam `n` >= 0       — the memory layer: nutrient left behind by the dead.
//!
//! Life needs a seed (biomass spreading from neighbours) AND nutrient (local
//! loam) to grow, and growth eats the loam. Death — from age or crowding —
//! deposits loam back into the ground. So the dead enrich the soil, and the
//! enriched soil decides what gets to live next. Left alone, the world
//! organises itself into travelling waves of growth chasing recovering ground.
//!
//! No dependencies; std only. Rendered with truecolor half-block characters,
//! so each terminal row shows two grid rows.

use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

// ---- a tiny PRNG, so we need no crates --------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // never let the state be zero
        Rng(seed | 1)
    }
    fn next_u64(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn unit(&mut self) -> f32 {
        // [0,1)
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

// ---- the world --------------------------------------------------------------

struct World {
    w: usize,
    h: usize,
    bio: Vec<f32>,  // biomass, [0,1]
    loam: Vec<f32>, // nutrient, >= 0
    mem: Vec<f32>,  // sediment: permanent record of all life ever, never forgets
    // scratch buffers so a step is double-buffered
    bio2: Vec<f32>,
    loam2: Vec<f32>,
    p: Params,
    rng: Rng, // for spontaneous spore ignition
}

#[derive(Clone)]
struct Params {
    growth: f32,    // r: growth rate
    spread: f32,    // weight of neighbour biomass as a seed
    self_seed: f32, // weight of own biomass as a seed
    seed_thr: f32,  // ignition threshold: seed below this can't grow (Allee effect)
    mortality: f32, // baseline death rate
    crowd: f32,     // crowding death scaling
    crowd_thr: f32, // crowd pressure above which crowding kills
    starve: f32,    // starvation death scaling when soil runs low
    starve_thr: f32,// soil level below which life starts to starve
    uptake: f32,    // loam consumed per unit growth
    yield_: f32,    // loam deposited per unit death
    leach: f32,     // loam lost to leaching per step
    diffuse: f32,   // loam diffusion rate
    regen: f32,     // bedrock weathering: soil recovers toward `bedrock`
    bedrock: f32,   // target loam level that regen pulls toward
    spore: f32,     // spontaneous-ignition rate on empty, fertile ground
    spore_min: f32, // minimum loam for a spore to take (only rich ground sprouts)
    mem_rate: f32,  // how fast living biomass lays down permanent sediment
    ancestry: f32,  // how strongly old sediment makes ground a touch more fertile
    dt: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            // The "waves" regime: a perpetual, self-sustaining excitable
            // medium. Spores wake colonies in rich soil; each throws off an
            // expanding wavefront; behind the front the soil is stripped and
            // the life starves and crashes to bare ground; the soil slowly
            // recovers and is reignited by a passing neighbour. Fronts collide
            // and curl into spirals. It never saturates and never dies.
            growth: 3.50,
            spread: 1.00,
            self_seed: 0.05,
            seed_thr: 0.20, // resting ground stays empty until a front arrives
            mortality: 0.05,
            crowd: 1.20,
            crowd_thr: 1.40,
            starve: 0.45,   // when the soil is stripped, life dies back
            starve_thr: 0.30,
            uptake: 1.30,   // a boom depletes the soil...
            yield_: 0.25,   // ...and death only partly returns it
            leach: 0.010,
            diffuse: 0.10,
            regen: 0.05,    // soil slowly recovers on its own
            bedrock: 1.00,
            spore: 0.00004, // dormant spores in rich soil occasionally wake
            spore_min: 0.70,
            mem_rate: 0.01, // sediment accumulates; observed, not fed back...
            ancestry: 0.0,  // ...unless ancestry > 0 makes old ground fertile
            dt: 0.5,
        }
    }
}

impl Params {
    /// Override one field by name; returns false if the key is unknown.
    /// Lets us explore regimes from the command line without recompiling.
    fn set(&mut self, key: &str, v: f32) -> bool {
        match key {
            "growth" => self.growth = v,
            "spread" => self.spread = v,
            "self_seed" => self.self_seed = v,
            "seed_thr" => self.seed_thr = v,
            "mortality" => self.mortality = v,
            "crowd" => self.crowd = v,
            "crowd_thr" => self.crowd_thr = v,
            "starve" => self.starve = v,
            "starve_thr" => self.starve_thr = v,
            "uptake" => self.uptake = v,
            "yield" => self.yield_ = v,
            "leach" => self.leach = v,
            "diffuse" => self.diffuse = v,
            "regen" => self.regen = v,
            "bedrock" => self.bedrock = v,
            "spore" => self.spore = v,
            "spore_min" => self.spore_min = v,
            "mem_rate" => self.mem_rate = v,
            "ancestry" => self.ancestry = v,
            "dt" => self.dt = v,
            _ => return false,
        }
        true
    }
}

/// Named regimes discovered while tuning the world. The default params are
/// the "fizz" regime; presets reshape them into the other attractors.
fn apply_preset(p: &mut Params, name: &str) {
    match name {
        // The default params already are the flagship "waves" regime.
        "" | "waves" => {}
        // Perpetual sparkling colonies: sharp starvation crashes blooms before
        // they can spread far, so the world fizzes with small short-lived
        // patches instead of broad waves. Like a sparkling bacterial culture.
        "fizz" => {
            p.growth = 2.4;
            p.spread = 0.9;
            p.seed_thr = 0.24;
            p.crowd_thr = 1.40;
            p.starve = 0.80;
            p.starve_thr = 0.25;
            p.uptake = 1.20;
            p.yield_ = 0.25;
            p.regen = 0.03;
            p.spore = 0.00015;
        }
        // Frozen ring solitons: no starvation, no spores -> expanding waves
        // pin into stationary hollow rings and hold that shape indefinitely.
        "rings" => {
            p.growth = 2.4;
            p.spread = 0.9;
            p.seed_thr = 0.24;
            p.crowd_thr = 1.40;
            p.uptake = 1.20;
            p.yield_ = 0.25;
            p.regen = 0.03;
            p.starve = 0.0;
            p.spore = 0.0;
        }
        // Ancestral grounds: the permanent sediment feeds gently back, so
        // ground that has long carried life weathers to richer soil and draws
        // life back. Waves organise into larger, more persistent spirals that
        // trace old lineages of place. Push ancestry higher and the past
        // overwhelms the present — the world ossifies and stops changing.
        "ancestral" => {
            p.ancestry = 0.08;
            p.mem_rate = 0.02;
        }
        // Ecological succession: one dramatic sweep of expanding circular
        // wavefronts that colonise the whole world, then settle. A transient.
        "succession" => {
            p.growth = 2.0;
            p.spread = 0.9;
            p.seed_thr = 0.30;
            p.crowd_thr = 1.80;
            p.uptake = 0.70;
            p.yield_ = 0.30;
            p.regen = 0.08;
            p.starve = 0.0;
            p.spore = 0.0;
        }
        _ => eprintln!(
            "loam: unknown preset '{name}' (try: waves, fizz, rings, ancestral, succession)"
        ),
    }
}

impl World {
    fn new(w: usize, h: usize, seed: u64) -> Self {
        let n = w * h;
        let mut rng = Rng::new(seed);
        let mut bio = vec![0.0f32; n];
        let mut loam = vec![0.0f32; n];
        // Start with fertile, gently uneven ground.
        for i in 0..n {
            loam[i] = 0.85 + 0.15 * rng.unit();
        }
        // Plant a handful of dense blobs — above the ignition threshold so
        // fronts can actually start (isolated cells would just die).
        let blobs = 6 + (rng.next_u64() % 6) as usize;
        for _ in 0..blobs {
            let cx = (rng.next_u64() as usize) % w;
            let cy = (rng.next_u64() as usize) % h;
            let r = 3 + (rng.next_u64() % 4) as i32;
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                    let x = ((cx as i32 + dx).rem_euclid(w as i32)) as usize;
                    let y = ((cy as i32 + dy).rem_euclid(h as i32)) as usize;
                    bio[y * w + x] = 0.7 + 0.3 * rng.unit();
                }
            }
        }
        World {
            w,
            h,
            bio,
            loam,
            mem: vec![0.0; n],
            bio2: vec![0.0; n],
            loam2: vec![0.0; n],
            p: Params::default(),
            rng: Rng::new(seed ^ 0x9E3779B97F4A7C15),
        }
    }

    #[inline]
    fn idx(&self, x: usize, y: usize) -> usize {
        y * self.w + x
    }

    /// Sum of the 8 neighbours of (x,y) for a field, toroidal wrap.
    #[inline]
    fn neigh_sum(&self, field: &[f32], x: usize, y: usize) -> f32 {
        let w = self.w;
        let h = self.h;
        let xm = if x == 0 { w - 1 } else { x - 1 };
        let xp = if x == w - 1 { 0 } else { x + 1 };
        let ym = if y == 0 { h - 1 } else { y - 1 };
        let yp = if y == h - 1 { 0 } else { y + 1 };
        field[ym * w + xm]
            + field[ym * w + x]
            + field[ym * w + xp]
            + field[y * w + xm]
            + field[y * w + xp]
            + field[yp * w + xm]
            + field[yp * w + x]
            + field[yp * w + xp]
    }

    fn step(&mut self) {
        let p = self.p.clone();
        for y in 0..self.h {
            for x in 0..self.w {
                let i = self.idx(x, y);
                let b = self.bio[i];
                let n = self.loam[i];
                let bsum = self.neigh_sum(&self.bio, x, y);
                let nsum = self.neigh_sum(&self.loam, x, y);

                // Growth: needs a seed (neighbours or self) ABOVE the ignition
                // threshold and nutrient, saturates as biomass approaches 1.
                let seed = p.spread * (bsum / 8.0) + p.self_seed * b;
                let ignited = (seed - p.seed_thr).max(0.0);
                let mut growth = p.growth * ignited * n * (1.0 - b);
                // can't consume more loam than is present
                let max_growth = n / p.uptake.max(1e-6);
                if growth > max_growth {
                    growth = max_growth;
                }

                // Death: baseline + crowding (too dense) + starvation (soil
                // stripped below the threshold). Starvation is the slow
                // inhibitor that makes each patch a relaxation oscillator.
                let pressure = b + bsum / 8.0;
                let crowding = p.crowd * (pressure - p.crowd_thr).max(0.0);
                let starvation = p.starve * (p.starve_thr - n).max(0.0) / p.starve_thr.max(1e-6);
                let death = (p.mortality + crowding + starvation) * b;

                let nb = (b + p.dt * (growth - death)).clamp(0.0, 1.0);

                // Loam: -consumed by growth, +deposited by death, -leached,
                // +/- diffusion toward the neighbourhood mean.
                let consumed = growth * p.uptake;
                let deposited = death * p.yield_;
                let diff = p.diffuse * (nsum / 8.0 - n);
                // Ancestry: ground that has long carried life weathers back to a
                // slightly richer bedrock — a faint heritability of place. Off
                // (ancestry = 0) by default, so sediment is pure observation.
                let bedrock = p.bedrock + p.ancestry * (self.mem[i]).tanh();
                let regen = p.regen * (bedrock - n);
                let nn = (n + p.dt * (deposited - consumed - p.leach * n + diff + regen)).max(0.0);

                self.bio2[i] = nb;
                self.loam2[i] = nn;
                // Sediment: a permanent record of life, laid down and never lost.
                self.mem[i] += p.mem_rate * p.dt * b;
            }
        }
        std::mem::swap(&mut self.bio, &mut self.bio2);
        std::mem::swap(&mut self.loam, &mut self.loam2);

        // Spontaneous spores: empty, rich ground occasionally wakes a small
        // colony — big enough to clear the ignition threshold and throw off a
        // wave. This keeps the world perpetually nucleating new life instead
        // of freezing into static spots.
        if p.spore > 0.0 {
            let rate = p.spore * p.dt;
            for y in 0..self.h {
                for x in 0..self.w {
                    let i = self.idx(x, y);
                    if self.bio[i] < 0.02
                        && self.loam[i] > p.spore_min
                        && self.rng.unit() < rate
                    {
                        self.stamp_blob(x, y, 2, 0.75);
                    }
                }
            }
        }
    }

    /// Stamp a small filled disk of biomass into the live buffer.
    fn stamp_blob(&mut self, cx: usize, cy: usize, r: i32, val: f32) {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                let x = ((cx as i32 + dx).rem_euclid(self.w as i32)) as usize;
                let y = ((cy as i32 + dy).rem_euclid(self.h as i32)) as usize;
                let j = y * self.w + x;
                if self.bio[j] < val {
                    self.bio[j] = val;
                }
            }
        }
    }

    /// Aggregate stats for the status line: (mean biomass, mean loam, alive fraction).
    fn stats(&self) -> (f32, f32, f32) {
        let mut tb = 0.0f32;
        let mut tl = 0.0f32;
        let mut alive = 0.0f32;
        for i in 0..self.bio.len() {
            tb += self.bio[i];
            tl += self.loam[i];
            if self.bio[i] > 0.05 {
                alive += 1.0;
            }
        }
        let cells = self.bio.len() as f32;
        (tb / cells, tl / cells, alive / cells)
    }

    /// Richer stats for headless analysis:
    /// (mean_bio, std_bio, mean_loam, std_loam, alive_frac, interface_frac).
    /// interface_frac = fraction of cells on a living/dead boundary, a proxy
    /// for spatial structure (0 = uniform field, high = lots of edges/waves).
    fn stats_full(&self) -> (f32, f32, f32, f32, f32, f32) {
        let cells = self.bio.len() as f32;
        let (mut tb, mut tl) = (0.0f32, 0.0f32);
        for i in 0..self.bio.len() {
            tb += self.bio[i];
            tl += self.loam[i];
        }
        let (mb, ml) = (tb / cells, tl / cells);
        let (mut vb, mut vl) = (0.0f32, 0.0f32);
        let (mut alive, mut interface) = (0.0f32, 0.0f32);
        for y in 0..self.h {
            for x in 0..self.w {
                let i = self.idx(x, y);
                let b = self.bio[i];
                vb += (b - mb) * (b - mb);
                vl += (self.loam[i] - ml) * (self.loam[i] - ml);
                let me_alive = b > 0.05;
                if me_alive {
                    alive += 1.0;
                }
                // does any 8-neighbour differ in alive-ness?
                let bsum_alive_diff = {
                    let w = self.w;
                    let h = self.h;
                    let xm = if x == 0 { w - 1 } else { x - 1 };
                    let xp = if x == w - 1 { 0 } else { x + 1 };
                    let ym = if y == 0 { h - 1 } else { y - 1 };
                    let yp = if y == h - 1 { 0 } else { y + 1 };
                    let nb = [
                        self.bio[ym * w + xm], self.bio[ym * w + x], self.bio[ym * w + xp],
                        self.bio[y * w + xm], self.bio[y * w + xp],
                        self.bio[yp * w + xm], self.bio[yp * w + x], self.bio[yp * w + xp],
                    ];
                    nb.iter().any(|&v| (v > 0.05) != me_alive)
                };
                if bsum_alive_diff {
                    interface += 1.0;
                }
            }
        }
        (mb, (vb / cells).sqrt(), ml, (vl / cells).sqrt(), alive / cells, interface / cells)
    }
}

// ---- scoring & sweep --------------------------------------------------------

/// Run a config headless and score how "excitable" the dynamics are.
/// Returns (score, mean_alive, mean_interface, osc) over the post-transient tail.
fn score_config(p: &Params, w: usize, h: usize, seed: u64, steps: u64) -> (f32, f32, f32, f32) {
    let mut world = World::new(w, h, seed);
    world.p = p.clone();
    // Measure only the tail, so one-time empty->full transients don't count
    // as "oscillation". Sustained dynamics must survive into the final stretch.
    let warmup = steps * 7 / 10;
    let mut alive_acc = 0.0f32;
    let mut iface_acc = 0.0f32;
    let mut bio_series: Vec<f32> = Vec::new();
    let mut samples = 0.0f32;
    for t in 0..steps {
        world.step();
        if t >= warmup && t % 5 == 0 {
            let (mb, _sb, _ml, _sl, al, ifc) = world.stats_full();
            alive_acc += al;
            iface_acc += ifc;
            bio_series.push(mb);
            samples += 1.0;
        }
    }
    if samples == 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let mean_alive = alive_acc / samples;
    let mean_iface = iface_acc / samples;
    // temporal oscillation: std of mean biomass over the tail
    let bm = bio_series.iter().sum::<f32>() / bio_series.len() as f32;
    let osc = (bio_series.iter().map(|v| (v - bm) * (v - bm)).sum::<f32>()
        / bio_series.len() as f32)
        .sqrt();
    // We want, IN THE TAIL: alive strictly between extinct and saturated,
    // lots of edges (spatial structure that persists), and some temporal
    // motion. A persistently high interface is the real signal of living
    // structure; oscillation is a bonus. Saturated/extinct => iface ~ 0 => 0.
    let window = if mean_alive > 0.08 && mean_alive < 0.92 { 1.0 } else { 0.2 };
    let score = window * (3.0 * mean_iface + 2.0 * osc);
    (score, mean_alive, mean_iface, osc)
}

/// Grid-search the pivotal parameters and print the best configs.
fn sweep(w: usize, h: usize, seed: u64, steps: u64) {
    let base = Params::default();
    // Hunt the "scorched-earth" excitable regime: strip soil hard, recover
    // slowly, death returns little, dense interiors die back.
    let growths = [1.8f32, 2.4];
    let mortalities = [0.05f32, 0.09];
    let seed_thrs = [0.24f32, 0.32];
    let crowd_thrs = [1.2f32, 1.4, 1.6];
    let crowds = [1.2f32, 2.0];
    let uptakes = [1.2f32, 1.8, 2.6];
    let yields = [0.10f32, 0.25];
    let regens = [0.015f32, 0.03, 0.06];

    let mut results: Vec<(f32, f32, f32, f32, Params)> = Vec::new();
    let mut n = 0;
    for &g in &growths {
        for &m in &mortalities {
            for &st in &seed_thrs {
                for &ct in &crowd_thrs {
                    for &cr in &crowds {
                        for &up in &uptakes {
                            for &yl in &yields {
                                for &rg in &regens {
                                    let mut p = base.clone();
                                    p.growth = g;
                                    p.mortality = m;
                                    p.seed_thr = st;
                                    p.crowd_thr = ct;
                                    p.crowd = cr;
                                    p.uptake = up;
                                    p.yield_ = yl;
                                    p.regen = rg;
                                    let (sc, al, ifc, osc) =
                                        score_config(&p, w, h, seed, steps);
                                    results.push((sc, al, ifc, osc, p));
                                    n += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    results.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    eprintln!("swept {n} configs; top 18:");
    println!("score  alive  iface  osc    | grow mort seedT crowdT crowd uptk yld  regen");
    for (sc, al, ifc, osc, p) in results.iter().take(18) {
        println!(
            "{:.4} {:.3} {:.3} {:.4} | {:.1}  {:.2} {:.2}  {:.2}   {:.1}  {:.1}  {:.2} {:.3}",
            sc, al, ifc, osc, p.growth, p.mortality, p.seed_thr, p.crowd_thr,
            p.crowd, p.uptake, p.yield_, p.regen
        );
    }
}

// ---- rendering --------------------------------------------------------------

/// Colour for one grid cell: green-to-gold life over dark, red-brown loam.
fn cell_color(b: f32, n: f32) -> (u8, u8, u8) {
    let b = b.clamp(0.0, 1.0);
    let n = (n / 1.5).clamp(0.0, 1.0); // loam tends to sit below ~1.5

    // Bare ground: brown whose richness tracks loam (dark when depleted).
    let ground = (
        30.0 + 70.0 * n,
        18.0 + 38.0 * n,
        10.0 + 18.0 * n,
    );
    // Living: young growth is green, mature growth tips toward gold.
    let life = (
        40.0 + 200.0 * b,
        90.0 + 150.0 * b,
        30.0 + 20.0 * b,
    );
    // Blend ground -> life by biomass, with a soft knee so faint life shows.
    let t = (b * 1.3).min(1.0);
    let r = ground.0 * (1.0 - t) + life.0 * t;
    let g = ground.1 * (1.0 - t) + life.1 * t;
    let bl = ground.2 * (1.0 - t) + life.2 * t;
    (r as u8, g as u8, bl as u8)
}

fn render(world: &World, out: &mut String) {
    use std::fmt::Write as _;
    out.clear();
    out.push_str("\x1b[H"); // cursor home
    let w = world.w;
    // Two grid rows per text row using the upper half block.
    for ty in (0..world.h).step_by(2) {
        for x in 0..w {
            let top = world.idx(x, ty);
            let (tr, tg, tb) = cell_color(world.bio[top], world.loam[top]);
            if ty + 1 < world.h {
                let bot = world.idx(x, ty + 1);
                let (br, bg, bb) = cell_color(world.bio[bot], world.loam[bot]);
                // foreground = top (▀), background = bottom
                let _ = write!(
                    out,
                    "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m▀",
                    tr, tg, tb, br, bg, bb
                );
            } else {
                let _ = write!(out, "\x1b[38;2;{};{};{}m▀", tr, tg, tb);
            }
        }
        out.push_str("\x1b[0m\r\n");
    }
}

// ---- animated GIF export (pure std: palette + LZW, no crates) ---------------

/// A 256-entry palette: 16 biomass levels x 16 loam levels, coloured by the
/// same function the live renderer uses, so the GIF matches the terminal.
fn build_palette() -> [(u8, u8, u8); 256] {
    let mut pal = [(0u8, 0u8, 0u8); 256];
    for bi in 0..16usize {
        for ni in 0..16usize {
            let b = bi as f32 / 15.0;
            let n = (ni as f32 / 15.0) * 1.5; // cell_color rescales by /1.5
            pal[bi * 16 + ni] = cell_color(b, n);
        }
    }
    pal
}

/// Map a cell's (biomass, loam) to its palette index.
#[inline]
fn pal_index(b: f32, n: f32) -> u8 {
    let bi = (b.clamp(0.0, 1.0) * 15.0).round() as usize;
    let ni = ((n / 1.5).clamp(0.0, 1.0) * 15.0).round() as usize;
    (bi * 16 + ni) as u8
}

/// LSB-first bit packer for GIF's LZW code stream.
struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    nbits: u32,
}
impl BitWriter {
    fn new() -> Self {
        BitWriter { out: Vec::new(), acc: 0, nbits: 0 }
    }
    fn put(&mut self, code: u32, len: u32) {
        self.acc |= code << self.nbits;
        self.nbits += len;
        while self.nbits >= 8 {
            self.out.push((self.acc & 0xFF) as u8);
            self.acc >>= 8;
            self.nbits -= 8;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.out.push((self.acc & 0xFF) as u8);
        }
        self.out
    }
}

/// GIF variable-width LZW compression of one frame's indices.
fn lzw_compress(indices: &[u8], min_code_size: u32) -> Vec<u8> {
    let clear = 1u32 << min_code_size;
    let eoi = clear + 1;
    let mut bw = BitWriter::new();
    let mut code_size = min_code_size + 1;

    // dictionary: maps (prefix, next-byte) -> code
    let mut dict: std::collections::HashMap<(u32, u8), u32> = std::collections::HashMap::new();
    let mut next_code = eoi + 1;
    let reset = |d: &mut std::collections::HashMap<(u32, u8), u32>| {
        d.clear();
    };

    bw.put(clear, code_size);
    if indices.is_empty() {
        bw.put(eoi, code_size);
        return bw.finish();
    }
    let mut prefix = indices[0] as u32;
    for &k in &indices[1..] {
        if let Some(&code) = dict.get(&(prefix, k)) {
            prefix = code;
        } else {
            // Emit the prefix at the CURRENT width first...
            bw.put(prefix, code_size);
            // ...then widen, so the new width takes effect on the next code
            // (this emit-before-widen ordering is what spec decoders expect).
            if next_code == (1 << code_size) && code_size < 12 {
                code_size += 1;
            }
            dict.insert((prefix, k), next_code);
            next_code += 1;
            if next_code >= 4096 {
                bw.put(clear, code_size);
                reset(&mut dict);
                next_code = eoi + 1;
                code_size = min_code_size + 1;
            }
            prefix = k as u32;
        }
    }
    bw.put(prefix, code_size);
    bw.put(eoi, code_size);
    bw.finish()
}

/// GIF variable-width LZW decompression — used only to self-test the encoder
/// (and as a second, independent implementation of the width-growth timing).
#[cfg(test)]
fn lzw_decompress(data: &[u8], min_code_size: u32) -> Vec<u8> {
    let clear = 1u32 << min_code_size;
    let eoi = clear + 1;
    // bit reader, LSB-first
    let mut bitpos = 0usize;
    let read = |bitpos: &mut usize, len: u32| -> u32 {
        let mut v = 0u32;
        for i in 0..len {
            let byte = data.get(*bitpos / 8).copied().unwrap_or(0) as u32;
            let bit = (byte >> (*bitpos % 8)) & 1;
            v |= bit << i;
            *bitpos += 1;
        }
        v
    };

    let mut code_size = min_code_size + 1;
    let mut table: Vec<Vec<u8>> = (0..clear).map(|i| vec![i as u8]).collect();
    table.push(Vec::new()); // clear
    table.push(Vec::new()); // eoi
    let mut out = Vec::new();
    let mut prev: Option<usize> = None;

    loop {
        let code = read(&mut bitpos, code_size);
        if code == clear {
            table.truncate((eoi + 1) as usize);
            code_size = min_code_size + 1;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let entry = if (code as usize) < table.len() {
            table[code as usize].clone()
        } else {
            // code == table.len(): prev's string + its own first byte
            let p = table[prev.unwrap()].clone();
            let mut e = p.clone();
            e.push(p[0]);
            e
        };
        out.extend_from_slice(&entry);
        if let Some(pv) = prev {
            let mut new_entry = table[pv].clone();
            new_entry.push(entry[0]);
            table.push(new_entry);
            if table.len() == (1usize << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(code as usize);
    }
    out
}

/// Write LZW bytes as GIF sub-blocks (<=255 bytes each, 0x00 terminator).
fn write_subblocks(out: &mut Vec<u8>, data: &[u8]) {
    for chunk in data.chunks(255) {
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out.push(0x00);
}

/// Assemble a looping animated GIF from indexed frames (each `gw*gh`, scaled up
/// by `scale`). `delay_cs` is the per-frame delay in centiseconds.
fn write_gif(
    path: &str,
    gw: usize,
    gh: usize,
    scale: usize,
    palette: &[(u8, u8, u8); 256],
    frames: &[Vec<u8>],
    delay_cs: u16,
) -> io::Result<()> {
    let pw = gw * scale;
    let ph = gh * scale;
    let mut f = Vec::new();

    // Header + Logical Screen Descriptor
    f.extend_from_slice(b"GIF89a");
    f.extend_from_slice(&(pw as u16).to_le_bytes());
    f.extend_from_slice(&(ph as u16).to_le_bytes());
    f.push(0xF7); // global color table, 256 entries, 8-bit colour
    f.push(0x00); // background colour index
    f.push(0x00); // pixel aspect ratio
    for &(r, g, b) in palette.iter() {
        f.push(r);
        f.push(g);
        f.push(b);
    }

    // NETSCAPE2.0 loop-forever extension
    f.extend_from_slice(&[0x21, 0xFF, 0x0B]);
    f.extend_from_slice(b"NETSCAPE2.0");
    f.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00]);

    let mut scaled = vec![0u8; pw * ph];
    for frame in frames {
        // upscale grid indices to pixels
        for y in 0..ph {
            let sy = (y / scale) * gw;
            let row = y * pw;
            for x in 0..pw {
                scaled[row + x] = frame[sy + x / scale];
            }
        }
        // Graphic Control Extension (disposal=1, no transparency)
        f.extend_from_slice(&[0x21, 0xF9, 0x04, 0x04]);
        f.extend_from_slice(&delay_cs.to_le_bytes());
        f.extend_from_slice(&[0x00, 0x00]);
        // Image Descriptor (full frame, no local color table)
        f.push(0x2C);
        f.extend_from_slice(&[0, 0, 0, 0]); // left, top
        f.extend_from_slice(&(pw as u16).to_le_bytes());
        f.extend_from_slice(&(ph as u16).to_le_bytes());
        f.push(0x00);
        // Image data
        f.push(0x08); // LZW minimum code size
        let lzw = lzw_compress(&scaled, 8);
        write_subblocks(&mut f, &lzw);
    }

    f.push(0x3B); // trailer
    std::fs::write(path, &f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round-trip random index streams through LZW. Exercises code-width
    /// growth (>254 distinct strings) and a full dictionary reset (>4096).
    #[test]
    fn lzw_roundtrip() {
        // a cheap deterministic pseudo-random stream with structure
        let mut rng = Rng::new(0xC0FFEE);
        for &len in &[0usize, 1, 2, 5, 100, 4095, 4096, 4097, 20_000, 70_000] {
            for &modulus in &[2u64, 7, 16, 64, 200, 256] {
                let mut data = Vec::with_capacity(len);
                let mut run = 0u8;
                for i in 0..len {
                    // mix runs (long repeats) with noise to stress the dictionary
                    if i % 37 == 0 {
                        run = (rng.next_u64() % modulus) as u8;
                    }
                    let v = if rng.unit() < 0.5 {
                        run
                    } else {
                        (rng.next_u64() % modulus) as u8
                    };
                    data.push(v);
                }
                let packed = lzw_compress(&data, 8);
                let back = lzw_decompress(&packed, 8);
                assert_eq!(back, data, "len={len} modulus={modulus}");
            }
        }
    }
}

// ---- main -------------------------------------------------------------------

fn main() {
    use std::fmt::Write as _;
    let args: Vec<String> = std::env::args().collect();
    let mut w = 120usize;
    let mut h = 80usize;
    let mut steps: u64 = 100_000;
    let mut delay_ms = 40u64;
    let mut headless = false;
    let mut sweep_mode = false;
    let mut ascii_snapshot = false;
    let mut stride = 10u64;
    let mut preset = String::new();
    let mut field = String::from("life");
    let mut gif_path = String::new();
    let mut scale = 3usize;
    let mut warmup = 0u64;
    let mut frames = 150u64;
    let mut overrides: Vec<(String, f32)> = Vec::new();
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x1234_5678);

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-w" | "--width" => { i += 1; w = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(w); }
            "-h" | "--height" => { i += 1; h = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(h); }
            "-s" | "--steps" => { i += 1; steps = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(steps); }
            "-d" | "--delay" => { i += 1; delay_ms = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(delay_ms); }
            "--seed" => { i += 1; seed = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(seed); }
            "--headless" => { headless = true; }
            "--sweep" => { sweep_mode = true; }
            "--ascii" => { ascii_snapshot = true; }
            "--stride" => { i += 1; stride = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(stride); }
            "--preset" => { i += 1; preset = args.get(i).cloned().unwrap_or_default(); }
            "--field" => { i += 1; field = args.get(i).cloned().unwrap_or(field); }
            "--gif" => { i += 1; gif_path = args.get(i).cloned().unwrap_or_default(); }
            "--scale" => { i += 1; scale = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(scale); }
            "--warmup" => { i += 1; warmup = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(warmup); }
            "--frames" => { i += 1; frames = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(frames); }
            "--set" => {
                i += 1;
                if let Some(kv) = args.get(i) {
                    if let Some((k, v)) = kv.split_once('=') {
                        if let Ok(val) = v.parse::<f32>() {
                            overrides.push((k.to_string(), val));
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    if sweep_mode {
        sweep(w, h, seed, steps.max(900));
        return;
    }

    // Build the parameter set: defaults -> named preset -> explicit overrides.
    let mut params = Params::default();
    apply_preset(&mut params, &preset);
    for (k, v) in &overrides {
        if !params.set(k, *v) {
            eprintln!("loam: unknown parameter '{k}'");
        }
    }

    if ascii_snapshot {
        // Print downsampled ASCII frames every `stride` steps so spatial
        // structure (waves vs mush vs extinction) can be judged as text.
        let mut world = World::new(w, h, seed);
        world.p = params.clone();
        let ramp: &[u8] = b" .:-=+*#%@";
        for t in 0..steps {
            world.step();
            if t % stride == 0 {
                let (mb, _sb, ml, _sl, al, ifc) = world.stats_full();
                let alive_pct = al * 100.0;
                println!(
                    "--- step {t}  bio {mb:.3}  loam {ml:.3}  alive {alive_pct:.1}%  iface {ifc:.3} ---"
                );
                // pick the field to show and a scale that maps it into [0,1]
                let (data, scale): (&[f32], f32) = match field.as_str() {
                    "loam" => (&world.loam, 1.5),
                    "mem" => {
                        let mx = world.mem.iter().cloned().fold(0.0f32, f32::max);
                        (&world.mem, mx.max(1e-6))
                    }
                    _ => (&world.bio, 1.0),
                };
                // downsample to <=90 cols x <=40 rows by block averaging
                let cols = w.min(90);
                let rows = h.min(40);
                let sx = w / cols;
                let sy = h / rows;
                for ry in 0..rows {
                    let mut line = String::with_capacity(cols);
                    for rx in 0..cols {
                        let mut acc = 0.0f32;
                        let mut cnt = 0.0f32;
                        for dy in 0..sy {
                            for dx in 0..sx {
                                let xx = rx * sx + dx;
                                let yy = ry * sy + dy;
                                if xx < w && yy < h {
                                    acc += data[yy * w + xx];
                                    cnt += 1.0;
                                }
                            }
                        }
                        let v = (acc / cnt.max(1.0) / scale).clamp(0.0, 1.0);
                        let idx = ((v * (ramp.len() - 1) as f32).round() as usize)
                            .min(ramp.len() - 1);
                        line.push(ramp[idx] as char);
                    }
                    println!("{line}");
                }
            }
        }
        return;
    }

    let mut world = World::new(w, h, seed);
    world.p = params.clone();

    if !gif_path.is_empty() {
        // Render a looping animated GIF: run past the colonisation transient,
        // then capture `frames` frames, `stride` steps apart.
        let palette = build_palette();
        for _ in 0..warmup {
            world.step();
        }
        let stride = stride.max(1);
        let mut captured: Vec<Vec<u8>> = Vec::with_capacity(frames as usize);
        for _ in 0..frames {
            for _ in 0..stride {
                world.step();
            }
            let mut idx = vec![0u8; w * h];
            for j in 0..w * h {
                idx[j] = pal_index(world.bio[j], world.loam[j]);
            }
            captured.push(idx);
        }
        let delay_cs = (delay_ms / 10).max(2) as u16;
        match write_gif(&gif_path, w, h, scale, &palette, &captured, delay_cs) {
            Ok(()) => {
                let bytes = std::fs::metadata(&gif_path).map(|m| m.len()).unwrap_or(0);
                println!(
                    "wrote {gif_path}: {}x{}px, {frames} frames, {} KiB",
                    w * scale,
                    h * scale,
                    bytes / 1024
                );
            }
            Err(e) => eprintln!("loam: failed to write {gif_path}: {e}"),
        }
        return;
    }

    if headless {
        // CSV time series to stdout, no terminal control codes.
        println!("step,mean_bio,std_bio,mean_loam,std_loam,alive_frac,interface_frac");
        for t in 0..steps {
            world.step();
            if t % stride == 0 {
                let (mb, sb, ml, sl, al, ifc) = world.stats_full();
                println!("{t},{mb:.4},{sb:.4},{ml:.4},{sl:.4},{al:.4},{ifc:.4}");
            }
        }
        return;
    }

    // alt screen, hide cursor, clear
    print!("\x1b[?1049h\x1b[?25l\x1b[2J");
    let mut buf = String::with_capacity(w * h * 24);
    let stdout = io::stdout();

    for t in 0..steps {
        world.step();
        render(&world, &mut buf);
        let (mb, ml, alive) = world.stats();
        let mode = if preset.is_empty() { "waves" } else { preset.as_str() };
        let _ = write!(
            buf,
            "\x1b[0m  loam · {}  step {:>6}  seed {}   biomass {:.3}   loam {:.3}   alive {:>4.1}%   (Ctrl-C to leave)",
            mode, t, seed, mb, ml, alive * 100.0
        );
        {
            let mut lock = stdout.lock();
            let _ = lock.write_all(buf.as_bytes());
            let _ = lock.flush();
        }
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    }

    // restore
    print!("\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = io::stdout().flush();
}
