use std::{collections::HashMap, io::Read, time::Duration};
use win_shell_core::config::BarConfig;
use windows::core::w;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::{Performance::*, SystemInformation::*, Threading::GetSystemTimes};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Reading {
    pub label: &'static str,
    pub value: String,
}

#[derive(Default)]
pub(super) struct Sampler {
    cpu: Option<(u64, u64)>,
    gpu: Option<Gpu>,
    http: Option<reqwest::blocking::Client>,
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}
impl Sampler {
    fn cpu_load(&mut self) -> Option<u32> {
        let (mut idle, mut kernel, mut user) = Default::default();
        unsafe {
            GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()?;
        }
        let now = (ticks(idle), ticks(kernel) + ticks(user));
        let prev = self.cpu.replace(now)?;
        let total = now.1.checked_sub(prev.1)?;
        (100 * total.saturating_sub(now.0.checked_sub(prev.0)?))
            .checked_div(total)
            .map(|p| p as u32)
    }

    fn temperatures(&mut self) -> [Option<i32>; 2] {
        let mut get = || -> Option<serde_json::Value> {
            if self.http.is_none() {
                self.http = reqwest::blocking::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_millis(650))
                    .build()
                    .ok();
            }
            let response = self
                .http
                .as_ref()?
                .get("http://127.0.0.1:8085/data.json")
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
            serde_json::from_reader(response.take(2 * 1024 * 1024)).ok()
        };
        let mut temps = [None, None];
        if let Some(tree) = get() {
            collect(&tree, &mut temps);
        }
        temps
    }

    pub fn sample(&mut self, cfg: &BarConfig) -> Vec<Reading> {
        let mut rows = Vec::new();
        let mut percent = |label, value: Option<u32>| {
            rows.push(Reading {
                label,
                value: value.map_or_else(|| "—".into(), |x| format!("{x}%")),
            })
        };
        if cfg.cpu {
            percent("CPU", self.cpu_load());
        }
        if cfg.gpu {
            let gpu = self.gpu.get_or_insert_with(Gpu::new);
            percent("GPU", gpu.load());
        } else {
            self.gpu = None;
        }
        if cfg.ram {
            let mut m = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            percent(
                "RAM",
                unsafe { GlobalMemoryStatusEx(&mut m) }
                    .ok()
                    .map(|_| m.dwMemoryLoad),
            );
        }
        if cfg.temperatures {
            for (label, temp) in ["CPU °", "GPU °"].into_iter().zip(self.temperatures()) {
                rows.push(Reading {
                    label,
                    value: temp.map_or_else(|| "—".into(), |x| format!("{x}°C")),
                });
            }
        }
        rows
    }
}

// Report the hottest CPU core/package and GPU core, excluding memory and fan sensors.
fn collect(node: &serde_json::Value, temps: &mut [Option<i32>; 2]) {
    let id = node["SensorId"].as_str().unwrap_or("").to_ascii_lowercase();
    let name = node["Text"].as_str().unwrap_or("").to_ascii_lowercase();
    let index = if id.contains("cpu")
        && (name.contains("package")
            || name.contains("core")
            || name.contains("tctl")
            || name.contains("tdie"))
    {
        Some(0)
    } else if id.contains("gpu") && (name == "gpu" || name.contains("core")) {
        Some(1)
    } else {
        None
    };
    if let Some(i) = index.filter(|_| id.contains("/temperature/")) {
        let s = node["Value"].as_str().unwrap_or("");
        if let Ok(mut n) = s
            .split('°')
            .next()
            .unwrap_or("")
            .trim()
            .replace(',', ".")
            .parse::<f32>()
        {
            if s.contains("°F") {
                n = (n - 32.) / 1.8;
            }
            if (-40.0..=150.0).contains(&n) {
                temps[i] = Some(temps[i].unwrap_or(-40).max(n.round() as i32));
            }
        }
    }
    if let Some(children) = node["Children"].as_array() {
        for child in children {
            collect(child, temps);
        }
    }
}

// PDH gives one instance per process per physical engine. Display the busiest engine.
struct Gpu {
    query: isize,
    counter: isize,
}
impl Gpu {
    fn new() -> Self {
        let mut gpu = Self {
            query: 0,
            counter: 0,
        };
        unsafe {
            if PdhOpenQueryW(None, 0, &mut gpu.query) == 0 {
                PdhAddEnglishCounterW(
                    gpu.query,
                    w!(r"\GPU Engine(*)\Utilization Percentage"),
                    0,
                    &mut gpu.counter,
                );
            }
        }
        gpu
    }
    fn load(&self) -> Option<u32> {
        unsafe {
            if self.counter == 0 || PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut bytes, mut count) = (0, 0);
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                None,
            ) != PDH_MORE_DATA
                || bytes > 16_777_216
            {
                return None;
            }
            let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
            let ptr = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                Some(ptr),
            ) != 0
                || count as usize
                    > buffer.len() * 8 / std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()
            {
                return None;
            }
            let mut engines = HashMap::new();
            for entry in std::slice::from_raw_parts(ptr, count as usize) {
                if entry.FmtValue.CStatus > 1 || entry.szName.is_null() {
                    continue;
                }
                let name = entry.szName.to_string().ok()?;
                if let Some((_, engine)) = name.split_once("_luid_") {
                    *engines.entry(engine.to_owned()).or_insert(0.0) +=
                        entry.FmtValue.Anonymous.doubleValue;
                }
            }
            engines
                .into_values()
                .reduce(f64::max)
                .map(|v| v.round().clamp(0., 100.) as u32)
        }
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}

#[test]
fn sensors() {
    let mut temps = [None, None];
    collect(
        &serde_json::json!({"Children":[
            {"SensorId":"/intelcpu/0/temperature/1","Text":"CPU Package","Value":"54,6 °C"},
            {"SensorId":"/gpu-nvidia/0/temperature/0","Text":"GPU Core","Value":"104 °F"},
            {"SensorId":"/gpu-nvidia/0/temperature/1","Text":"GPU Memory","Value":"90 °C"}
        ]}),
        &mut temps,
    );
    assert_eq!(temps, [Some(55), Some(40)]);
}
