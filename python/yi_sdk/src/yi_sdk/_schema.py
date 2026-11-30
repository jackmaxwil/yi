"""`schema=`: a JSON schema from a class, the answer's JSON found in its text and checked, then built.

Over `yi acp`, `--schema` puts the instruction in the session's system text but nothing checks the
reply (only `yi ask` validates), so the check runs here, on the same keyword subset Yi's own
validator implements: type, properties, required, items, enum, plus `anyOf` for an Optional field
(Yi's own subset cannot say "or null", and a keyword it does not implement it leaves unchecked)."""
import dataclasses, json, re, types, typing

PRIMITIVES = {str: "string", int: "integer", float: "number", bool: "boolean"}


def _optional(tp):
    args = typing.get_args(tp)
    if typing.get_origin(tp) in (typing.Union, types.UnionType) and type(None) in args:
        rest = [a for a in args if a is not type(None)]
        return rest[0] if len(rest) == 1 else None
    return None


def _fields(tp):
    """(name, type, required) for a dataclass or a TypedDict, else None."""
    if dataclasses.is_dataclass(tp):
        hints = typing.get_type_hints(tp)
        return [(f.name, hints[f.name], f.default is dataclasses.MISSING and f.default_factory is dataclasses.MISSING)
                for f in dataclasses.fields(tp)]
    if typing.is_typeddict(tp):
        hints = typing.get_type_hints(tp)
        return [(name, hint, name in tp.__required_keys__) for name, hint in hints.items()]
    return None


def schema_of(tp):
    """The JSON schema of a class, a `list[...]` of one, or a schema dict given as is."""
    if isinstance(tp, dict):
        return tp
    inner = _optional(tp)
    if inner is not None:
        return {"anyOf": [schema_of(inner), {"type": "null"}]}
    if tp in PRIMITIVES:
        return {"type": PRIMITIVES[tp]}
    origin = typing.get_origin(tp)
    if origin is list:
        (item,) = typing.get_args(tp) or (object,)
        return {"type": "array"} if item is object else {"type": "array", "items": schema_of(item)}
    if origin is dict or tp is dict:
        return {"type": "object"}
    if origin is typing.Literal:
        return {"enum": list(typing.get_args(tp))}
    fields = _fields(tp)
    if fields is None:
        raise TypeError(f"schema= takes a dataclass, a TypedDict, list[...] of one, or a JSON schema dict, not {tp!r}")
    return {"type": "object", "properties": {name: schema_of(hint) for name, hint, _ in fields},
            "required": [name for name, _, required in fields if required]}


def check(schema, value, path="$"):
    """None when `value` matches; else the first mismatch, worded as Yi's validator words it."""
    if "anyOf" in schema:
        misses = [check(sub, value, path) for sub in schema["anyOf"]]
        return None if None in misses else misses[0]
    expected = schema.get("type")
    kinds = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None)}
    if expected == "integer":
        ok = isinstance(value, int) and not isinstance(value, bool)
    elif expected == "number":
        ok = isinstance(value, (int, float)) and not isinstance(value, bool)
    else:
        ok = expected is None or isinstance(value, kinds.get(expected, object))
    if not ok:
        return f"{path}: expected {expected}, found {type(value).__name__}"
    if "enum" in schema and not any(type(value) is type(v) and value == v for v in schema["enum"]):
        return f"{path}: {value!r} is not one of the allowed values"
    if isinstance(value, dict):
        for name in schema.get("required", ()):
            if name not in value:
                return f"{path}: missing required property {name}"
        for name, sub in schema.get("properties", {}).items():
            if name in value and (bad := check(sub, value[name], f"{path}.{name}")):
                return bad
    if isinstance(value, list) and "items" in schema:
        for index, item in enumerate(value):
            if bad := check(schema["items"], item, f"{path}[{index}]"):
                return bad
    return None


def build(tp, value):
    """An instance of `tp` from JSON that already passed [check]."""
    inner = _optional(tp)
    if inner is not None:
        return None if value is None else build(inner, value)
    if typing.get_origin(tp) is list:
        (item,) = typing.get_args(tp) or (object,)
        return [build(item, v) for v in value]
    fields = None if isinstance(tp, dict) else _fields(tp)
    if fields is None:
        return value
    built = {name: build(hint, value[name]) for name, hint, _ in fields if name in value}
    return tp(**built) if dataclasses.is_dataclass(tp) else built


def extract(text):
    """The JSON value in a reply: the whole text, else the last fenced block, else the first value."""
    text = text.strip()
    try:
        return json.loads(text)
    except ValueError:
        pass
    for block in reversed(re.findall(r"```[^\n]*\n(.*?)```", text, re.S)):
        try:
            return json.loads(block)
        except ValueError:
            continue
    start = min((i for i in (text.find("{"), text.find("[")) if i >= 0), default=-1)
    if start < 0:
        raise ValueError("answer contains no JSON value")
    return json.JSONDecoder().raw_decode(text[start:])[0]


def value_of(tp, text):
    """(value, None) for a reply that matches, else (None, why)."""
    try:
        found = extract(text)
    except ValueError as error:
        return None, f"answer is not valid JSON: {error}"
    bad = check(schema_of(tp), found)
    return (None, bad) if bad else (build(tp, found), None)
