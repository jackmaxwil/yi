import yi_sdk as yi


@yi.tool
def order_status(order_id: str) -> str:
    "Look up one order in the shop's database."
    return {"1182": "shipped"}.get(order_id, "unknown")


script = [{"tool": "order_status", "args": {"order_id": "1182"}}, "It shipped."]
with yi.testing.faux(replies=script) as model:
    a = yi.ask("Where is order 1182?", tools=[order_status], model=model, approve=lambda call: call.tool == "order_status")
print(a)
