use hush_core::fleet::{Core, CoreClass, CoreRequest, CoreSet, MachineInfo};
use std::collections::BTreeMap;

/// Why a claim was refused, worded for the agent that asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoCores {
    #[error("asked for no cores; ask for at least 1")]
    Nothing,
    #[error("this machine has no core {missing}; its cores are {all}")]
    Unknown { missing: CoreSet, all: CoreSet },
    #[error("cores {taken} are already claimed; free: {free}")]
    Taken { taken: CoreSet, free: Free },
    #[error(
        "cannot give {wanted} cores: {free} free, and one physical core always stays unclaimed, \
         so at most {limit} can be claimed now"
    )]
    TooMany {
        wanted: usize,
        limit: usize,
        free: Free,
    },
}

/// Unclaimed logical cores by class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Free(Vec<(CoreClass, usize)>);

impl std::fmt::Display for Free {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        for (i, (class, count)) in self.0.iter().enumerate() {
            let class = match class {
                CoreClass::Performance => "performance",
                CoreClass::Efficiency => "efficiency",
                CoreClass::LowPower => "low-power",
                CoreClass::Uniform => "",
            };
            let comma = if i > 0 { ", " } else { "" };
            write!(f, "{}", format!("{comma}{count} {class}").trim_end())?;
        }
        Ok(())
    }
}

/// A physical core with threads nobody holds.
struct Group {
    class: CoreClass,
    free: Vec<u16>,
    /// None of its threads is claimed.
    whole: bool,
}

/// Pick cores for a request, given those already claimed on the machine.
///
/// A count is filled with whole physical cores, so two agents rarely share one through
/// hyperthreads. A core is split only for an odd remainder. One physical core is never
/// claimed, exact requests included: the system and hush itself need somewhere to run.
pub fn choose(
    info: &MachineInfo,
    taken: &CoreSet,
    request: &CoreRequest,
) -> Result<CoreSet, NoCores> {
    let groups = groups(&info.cores, taken);
    let whole: Vec<&Group> = groups.iter().filter(|g| g.whole).collect();
    let free = || count_free(&groups);
    let available: usize = groups.iter().map(|g| g.free.len()).sum();
    let smallest = whole.iter().map(|g| g.free.len()).min();
    let limit = smallest.map_or(0, |reserve| available - reserve);
    let too_many = |wanted| NoCores::TooMany {
        wanted,
        limit,
        free: free(),
    };

    match request {
        CoreRequest::Exact { cores } => {
            if cores.is_empty() {
                return Err(NoCores::Nothing);
            }
            let all: CoreSet = info.cores.iter().map(|c| c.index).collect();
            let missing: CoreSet = cores.iter().filter(|c| !all.contains(*c)).collect();
            if !missing.is_empty() {
                return Err(NoCores::Unknown { missing, all });
            }
            if cores.overlaps(taken) {
                return Err(NoCores::Taken {
                    taken: cores.iter().filter(|c| taken.contains(*c)).collect(),
                    free: free(),
                });
            }
            let untouched = |g: &&Group| !g.free.iter().any(|c| cores.contains(*c));
            if !whole.iter().any(untouched) {
                return Err(too_many(cores.len()));
            }
            Ok(cores.clone())
        }
        CoreRequest::Count { count, prefer } => {
            let count = usize::from(*count);
            if count == 0 {
                return Err(NoCores::Nothing);
            }
            if count > limit {
                return Err(too_many(count));
            }
            Ok(fill(groups, count, *prefer))
        }
    }
}

fn groups(cores: &[Core], taken: &CoreSet) -> Vec<Group> {
    let mut by_physical: BTreeMap<u16, Vec<&Core>> = BTreeMap::new();
    for core in cores {
        by_physical.entry(core.physical).or_default().push(core);
    }
    by_physical
        .into_values()
        .map(|threads| {
            let mut free: Vec<u16> = threads.iter().map(|c| c.index).collect();
            free.sort_unstable();
            free.retain(|c| !taken.contains(*c));
            Group {
                class: threads[0].class,
                whole: free.len() == threads.len(),
                free,
            }
        })
        .filter(|g| !g.free.is_empty())
        .collect()
}

/// `count` must be within the limit computed by [`choose`].
fn fill(mut groups: Vec<Group>, count: usize, prefer: Option<CoreClass>) -> CoreSet {
    // The preferred class, then the next most similar, faster first.
    let wanted = speed(prefer.unwrap_or(CoreClass::Performance));
    let distance = |g: &Group| (speed(g.class).abs_diff(wanted), speed(g.class));
    groups.sort_by_key(distance);

    // Keep the least wanted core free, unless only giving up a smaller one leaves enough.
    let available: usize = groups.iter().map(|g| g.free.len()).sum();
    let reserve =
        (0..groups.len()).rfind(|i| groups[*i].whole && available - groups[*i].free.len() >= count);
    if let Some(reserve) = reserve {
        groups.remove(reserve);
    }

    let mut chosen: Vec<u16> = Vec::with_capacity(count);
    let mut take = |from: &mut dyn Iterator<Item = &mut Group>, split: bool| {
        for group in from {
            let missing = count - chosen.len();
            if split || (group.whole && group.free.len() <= missing) {
                let taken = missing.min(group.free.len());
                chosen.extend(group.free.drain(..taken));
            }
        }
    };
    if let Some(class) = prefer {
        let same = |g: &&mut Group| g.class == class;
        take(&mut groups.iter_mut().filter(same), false);
        take(&mut groups.iter_mut().filter(same), true);
    }
    take(&mut groups.iter_mut(), false);
    // Already shared cores before breaking up another whole one.
    groups.sort_by_key(|g| g.whole);
    take(&mut groups.iter_mut(), true);
    chosen.into_iter().collect()
}

fn speed(class: CoreClass) -> u8 {
    match class {
        CoreClass::Performance | CoreClass::Uniform => 0,
        CoreClass::Efficiency => 1,
        CoreClass::LowPower => 2,
    }
}

fn count_free(groups: &[Group]) -> Free {
    let classes = [
        CoreClass::Performance,
        CoreClass::Uniform,
        CoreClass::Efficiency,
        CoreClass::LowPower,
    ];
    let count = |class| -> usize {
        let same = groups.iter().filter(|g| g.class == class);
        same.map(|g| g.free.len()).sum()
    };
    let counted = classes.into_iter().map(|c| (c, count(c)));
    Free(counted.filter(|(_, n)| *n > 0).collect())
}
