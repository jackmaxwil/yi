const pane = require("@yi/pane");

module.exports = {
    view(ctx) {
        const q = ctx.http.get("http://ci-ubuntu:9100/queue");
        return [pane.stat("Waiting", q.waiting), pane.stat("Lost", q.missing.count)];
    },
};
