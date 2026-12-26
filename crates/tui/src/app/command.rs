pub enum Command {
    Prompt(String),
    Steer(String),
    PromptImages(String, Vec<crate::clipboard::ClipImage>),
    SteerImages(String, Vec<crate::clipboard::ClipImage>),
    /// A queued message the person took back to edit; the run may have read it already.
    Unsteer(String),
    /// E1: the rewind itself is synchronous on the render thread; the
    /// summarizer call it earns is not.
    SummarizeBranch(yi_runtime::BranchStub),
    Slash(String),
    Rewrite {
        ask: u64,
        length: yi_types::config::RewriteLength,
        draft: String,
    },
    RewriteLength(yi_types::config::RewriteLength),
    /// `auto` when nobody typed `/recap`.
    Recap {
        ask: u64,
        auto: bool,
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
    /// A value from the secret card: the broker takes it and the keychain keeps it.
    KeepSecret {
        name: yi_types::secret::SecretName,
        value: yi_types::secret::SecretValue,
    },
    Shutdown,
}
