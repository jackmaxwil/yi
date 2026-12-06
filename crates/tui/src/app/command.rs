pub enum Command {
    Prompt(String),
    Steer(String),
    PromptImages(String, Vec<crate::clipboard::ClipImage>),
    SteerImages(String, Vec<crate::clipboard::ClipImage>),
    /// E1: the rewind itself is synchronous on the render thread; the
    /// summarizer call it earns is not.
    SummarizeBranch(yi_runtime::BranchStub),
    Slash(String),
    Rewrite {
        ask: u64,
        length: yi_types::config::RewriteLength,
        draft: String,
    },
    Suggest {
        ask: u64,
    },
    StopChild(String),
    ChildHistory(String),
    Answer {
        child_id: String,
        question: String,
        text: String,
    },
    Abort,
    InterruptToSend,
    /// A value typed into the masked `/secret` field: the broker takes it and the
    /// keychain keeps it, so the render thread never holds it past the send.
    KeepSecret {
        name: String,
        value: String,
    },
    Shutdown,
}
