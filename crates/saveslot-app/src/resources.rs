//! SaveSlot's own memory and CPU use, for the status bar (ADR-056).
//!
//! One app-wide [`ResourceMonitor`] samples this process every [`SAMPLE_EVERY`] on the background
//! executor (the reads are system calls, never on the main thread) and renders itself as the
//! status bar item. It notifies only when the figures change; GPUI then redraws the views that
//! contain it too, so that is at most one window redraw every 2 seconds. Only this process is read:
//! no other process, and nothing of the database server.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    px,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::i18n::t;

/// How often the figures are refreshed: often enough to follow a long query or an import, rare
/// enough to cost nothing noticeable (one `/proc` read, or its equivalent, per sample).
const SAMPLE_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourceUsage {
    /// Resident memory, in bytes.
    pub memory: u64,
    /// Share of the whole machine's CPU, 0–100 (one busy core of eight is 12.5).
    pub cpu: f32,
}

/// `sysinfo` reports a process's CPU as a percentage of one core (a busy process on eight cores
/// can read 800); the bar shows the share of the machine, which stays within 0–100.
fn cpu_share(per_core_percent: f32, cores: usize) -> f32 {
    if !per_core_percent.is_finite() || cores == 0 {
        return 0.;
    }
    (per_core_percent / cores as f32).clamp(0., 100.)
}

/// `3%`, `0%`, `100%`.
fn cpu_label(share: f32) -> String {
    format!("{:.0}%", share.clamp(0., 100.))
}

/// `182 MB` below a gigabyte, then `1.4 GB` (binary units, as the OS task managers show them).
fn memory_label(bytes: u64) -> String {
    const MB: f64 = 1024. * 1024.;
    const GB: f64 = MB * 1024.;
    let b = bytes as f64;
    if b < GB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.1} GB", b / GB)
    }
}

/// Owns the `sysinfo` state between samples: CPU use is the difference between two reads.
struct Sampler {
    /// `None` where the platform refuses to report on processes: the item then stays hidden.
    reader: Option<(System, Pid)>,
    cores: usize,
}

impl Sampler {
    fn new() -> Self {
        Self {
            reader: System::new().ok().zip(sysinfo::get_current_pid().ok()),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
        }
    }

    /// `None` where the platform does not report this process. The first sample's CPU is 0
    /// (there is no earlier read to compare with).
    fn sample(&mut self) -> Option<ResourceUsage> {
        let (system, pid) = self.reader.as_mut()?;
        let pid = *pid;
        // Only this process; nothing else on the machine is read.
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
        let p = system.process(pid)?;
        Some(ResourceUsage {
            memory: p.memory(),
            cpu: cpu_share(p.cpu_usage(), self.cores),
        })
    }
}

pub struct ResourceMonitor {
    usage: Option<ResourceUsage>,
    cores: usize,
    _task: Task<()>,
}

struct GlobalMonitor(Entity<ResourceMonitor>);

impl Global for GlobalMonitor {}

impl ResourceMonitor {
    /// The app-wide monitor, started on first use.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalMonitor>() {
            return g.0.clone();
        }
        let e = cx.new(Self::new);
        cx.set_global(GlobalMonitor(e.clone()));
        e
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let sampler = Sampler::new();
        let cores = sampler.cores;
        let task = cx.spawn(async move |this, cx| {
            let mut sampler = sampler;
            loop {
                let (back, usage) = cx
                    .background_executor()
                    .spawn(async move {
                        let usage = sampler.sample();
                        (sampler, usage)
                    })
                    .await;
                sampler = back;
                let alive = this.update(cx, |m, cx| {
                    if m.usage != usage {
                        m.usage = usage;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(SAMPLE_EVERY).await;
            }
        });
        Self {
            usage: None,
            cores,
            _task: task,
        }
    }

    #[cfg(test)]
    pub fn usage_for_test(&self) -> Option<ResourceUsage> {
        self.usage
    }
}

impl Render for ResourceMonitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(u) = self.usage else {
            return div().into_any_element();
        };
        let (cpu, memory) = (cpu_label(u.cpu), memory_label(u.memory));
        let tip = t!(
            "status-resources-tip",
            memory = memory.clone(),
            cpu = cpu.clone(),
            cores = self.cores
        );
        let part = |icon: IconName, text: String| {
            h_flex()
                .gap(px(4.))
                .child(Icon::new(icon).size_3())
                .child(text)
        };
        h_flex()
            .id("status-resources")
            .flex_shrink_0()
            .h_full()
            .px(px(6.))
            .gap(px(10.))
            .text_color(cx.theme().muted_foreground)
            .child(part(IconName::Cpu, cpu))
            .child(part(IconName::MemoryStick, memory))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_the_share_of_the_whole_machine() {
        assert_eq!(cpu_share(800., 8), 100.);
        assert_eq!(cpu_share(100., 8), 12.5);
        assert_eq!(cpu_share(0., 8), 0.);
        // Odd readings never show nonsense.
        assert_eq!(cpu_share(f32::NAN, 8), 0.);
        assert_eq!(cpu_share(-5., 8), 0.);
        assert_eq!(cpu_share(50., 0), 0.);
        assert_eq!(cpu_share(2000., 8), 100.);
    }

    #[test]
    fn labels_are_short_and_rounded() {
        assert_eq!(cpu_label(12.5), "12%");
        assert_eq!(cpu_label(0.2), "0%");
        assert_eq!(cpu_label(100.), "100%");
        assert_eq!(memory_label(182 * 1024 * 1024 + 300_000), "182 MB");
        assert_eq!(memory_label(1024 * 1024 * 1024 * 3 / 2), "1.5 GB");
        assert_eq!(memory_label(0), "0 MB");
    }

    /// Keeps one core busy for `ms` milliseconds.
    fn burn(ms: u64) {
        let until = std::time::Instant::now() + Duration::from_millis(ms);
        let mut x = 0u64;
        while std::time::Instant::now() < until {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
        std::hint::black_box(x);
    }

    #[test]
    fn this_process_is_sampled_and_cpu_follows_work() {
        // sysinfo skips a process whose previous read had no CPU time at all (it takes that for
        // the first read): a test binary can be that fresh, the running app never is.
        burn(100);
        let mut s = Sampler::new();
        let first = s
            .sample()
            .expect("this platform reports the current process");
        assert!(first.memory > 0, "{first:?}");
        // Longer than sysinfo's minimum interval between two CPU reads.
        burn(400);
        let second = s.sample().expect("a second sample");
        assert!(second.cpu > 0., "{second:?}");
        assert!(second.cpu <= 100., "{second:?}");
    }
}
