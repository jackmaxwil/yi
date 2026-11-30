"""`schema=`'s two halves that stay in Python: a JSON schema from a class, and the class built from
JSON the binary has already checked. Checking a reply is Yi's job (crates/runtime/src/schema.rs);
over ACP the binary does not do it yet, so `schema=` raises NotYet until apex/yi#2460."""
import dataclasses, types, typing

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


def build(tp, value):
    """An instance of `tp` from JSON the binary checked against the schema [schema_of] gives."""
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
