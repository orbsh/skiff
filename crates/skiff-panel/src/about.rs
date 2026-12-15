//! About — the build the console is running.
//!
//! Version comes from the crate; the git sha, commit subject and dirty bit come from
//! `build.rs` (`SKIFF_GIT_*`). A tree without `.git` has empty git metadata and the
//! surface shows only its version.
use leptos::prelude::*;

pub const VIEW: &str = "about";

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SHA: &str = env!("SKIFF_GIT_SHA");
const SUBJECT: &str = env!("SKIFF_GIT_SUBJECT");
const DIRTY: &str = env!("SKIFF_GIT_DIRTY");

#[component]
pub fn AboutView() -> impl IntoView {
    let sha = if DIRTY == "true" {
        format!("{SHA}-dirty")
    } else {
        SHA.to_string()
    };
    let has_git = !SHA.is_empty();
    view! {
        <div class="about">
            <header class="hdr">
                <span class="about-name">"skiff"</span>
                <span class="about-sub">"console"</span>
            </header>
            <div class="about-body">
                <div class="about-row">
                    <span class="about-k">"version"</span>
                    <span class="about-v">{VERSION}</span>
                </div>
                {has_git.then(|| view! {
                    <>
                        <div class="about-row">
                            <span class="about-k">"commit"</span>
                            <span class="about-v">{sha}</span>
                        </div>
                        <div class="about-row">
                            <span class="about-k">"subject"</span>
                            <span class="about-v about-subject">{SUBJECT}</span>
                        </div>
                    </>
                })}
                {(!has_git).then(|| view! {
                    <div class="about-note">"no git metadata in this build"</div>
                })}
            </div>
        </div>
    }
}
