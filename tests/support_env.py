"""Modifica solo la variable de prueba y preserva los valores vacíos de Windows."""

import os
from contextlib import contextmanager


@contextmanager
def override_env(name: str, value: str):
    previous = os.environ.get(name)
    os.environ[name] = value
    try:
        yield
    finally:
        if previous is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = previous


LOCAL_MODELS = [
    {"name": "ollama", "url": "http://127.0.0.1:11434", "model": "example-small", "style": "ollama", "vision": True},
    {"name": "qwen-iq4", "url": "http://127.0.0.1:12345", "model": "example-large", "style": "openai", "vision": False},
    {"name": "qwen-4b", "url": "http://127.0.0.1:11434", "model": "example-light", "style": "ollama", "vision": True},
    {"name": "gpt-oss", "url": "http://127.0.0.1:11434", "model": "example-text", "style": "ollama", "vision": False},
]


def config_with_local_models(config):
    providers = {**config["providers"], **{
        entry["name"]: {"enabled": True, "data": ["public", "synthetic", "personal", "work"]} for entry in LOCAL_MODELS
    }}
    return {**config, "local_models": LOCAL_MODELS, "providers": providers}
