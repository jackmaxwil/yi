const pane = require("@yi/pane");

module.exports = {
    view(ctx) {
        const q = ctx.http.get("http://ci-ubuntu:9100/queue");
        if (!q) {
            return [pane.stat("Waiting", "-"), pane.stat("Retrying", "-"), pane.stat("Done", "-")];
        }
        const files = q.files.map((f) => {
            const state = f.state === "retrying" ? { text: f.state, tone: "needs_you" } : f.state;
            return { name: f.name, state, tries: f.tries };
        });
        return [
            pane.stat("Waiting", q.waiting),
            pane.stat("Retrying", q.retrying, { tone: "needs_you" }),
            pane.stat("Done", q.done),
            pane.spark(q.history, { label: "last 10 minutes" }),
            pane.table(files, { columns: ["name", "state", "tries"], title: "Files", note: "last 10 minutes above" }),
        ];
    },
};
