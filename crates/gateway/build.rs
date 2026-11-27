fn main() {
    println!("cargo:rerun-if-changed=proto/nictus.proto");

    protorpc_build::compile_protos(&["./proto/nictus.proto"], &["./proto"])
        .expect("failed to compile Nictus gateway protocol");
}
