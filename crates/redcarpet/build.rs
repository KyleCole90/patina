//! Compiles the redcarpet 3.6.1 gem's Ruby-free C core (c/, MIT, see c/COPYING).
fn main() {
    let files = [
        "autolink.c", "buffer.c", "houdini_href_e.c", "houdini_html_e.c", "html.c", "markdown.c", "stack.c", "shim.c",
    ];
    let mut b = cc::Build::new();
    b.warnings(false).flag_if_supported("-fvisibility=hidden");
    for f in files {
        b.file(format!("c/{f}"));
        println!("cargo:rerun-if-changed=c/{f}");
    }
    b.compile("redcarpet");
}
