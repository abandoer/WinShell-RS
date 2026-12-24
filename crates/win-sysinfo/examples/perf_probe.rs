use std::time::Duration;
use win_sysinfo::perf::PerfSampler;

fn main() {
    let mut sampler = PerfSampler::new();
    let first = sampler.sample();
    std::thread::sleep(Duration::from_millis(600));
    let second = sampler.sample();
    println!("=== CPU ===");
    println!("{:#?}", second.cpu);
    println!("=== MEMORY ===");
    println!("{:#?}", second.memory);
    println!("=== DISKS ===");
    println!("{:#?}", second.disks);
    println!("=== ADAPTERS ===");
    println!("{:#?}", second.adapters);
    println!("=== GPUS ===");
    println!("{:#?}", second.gpus);
    let _ = first;
}
