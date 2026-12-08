fn main() {
    println!("cargo:rerun-if-changed=cfg.toml");
    println!("cargo:rerun-if-changed=partitions.csv");
    println!("cargo:rerun-if-changed=sdkconfig.defaults");
    embuild::espidf::sysenv::output();
}
