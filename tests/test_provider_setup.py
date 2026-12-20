"""Provider setup tests. Authentication and discovery are simulated."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import provider_setup
from chorastra.policy import PolicyError, load_config


class TestProviderSetup(unittest.TestCase):
    def test_auth_check_process_never_returns_client_output(self):
        with patch("chorastra.provider_setup.adapters.native_exe", return_value="example"), \
                patch("chorastra.provider_setup.subprocess.run") as run:
            run.return_value.returncode = 1
            self.assertEqual(provider_setup._client_status("agy", ("login", "--status")), "signed_out")
            self.assertEqual(run.call_args.kwargs["stdout"], provider_setup.subprocess.DEVNULL)
            self.assertEqual(run.call_args.kwargs["stderr"], provider_setup.subprocess.DEVNULL)

    def test_explicit_setup_preserves_policy_and_adds_detected_model(self):
        with tempfile.TemporaryDirectory() as temporary:
            home = Path(temporary)
            with patch("chorastra.provider_setup.discover_ollama", return_value=["example:latest"]):
                with self.assertRaises(PolicyError):
                    provider_setup.select_local(home, "invented")
                name = provider_setup.select_local(home, "example:latest")
                self.assertEqual(provider_setup.select_local(home, "example:latest"), name)
            cfg = load_config(home)
            self.assertEqual(cfg["local_models"][0]["name"], name)
            self.assertFalse(cfg["allow_commercial"])
            with self.assertRaises(PolicyError):
                provider_setup.configure_paid(home, 1)
            provider_setup.configure_paid(home, True)
            cfg = load_config(home)
            self.assertTrue(cfg["allow_commercial"])
            self.assertFalse(cfg["auto_commercial"])
