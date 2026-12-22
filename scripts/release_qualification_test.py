#!/usr/bin/env python3
"""Negative controls for artifact qualification's fail-closed reporting."""

import importlib.util
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest


SPEC = importlib.util.spec_from_file_location("release_qualification", Path(__file__).with_name("qualify-release.py"))
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class Qualification(unittest.TestCase):
    def test_missing_duplicate_or_out_of_order_cases_cannot_publish_evidence(self):
        complete = {engine: {"cases": list(release.CASES)} for engine in release.IMAGES}
        release.require_complete(complete)
        for cases in ([], list(release.CASES[:-1]), list(reversed(release.CASES)), [*release.CASES, release.CASES[-1]]):
            with self.subTest(cases=cases), self.assertRaises(RuntimeError):
                release.require_complete({**complete, "postgres": {"cases": cases}})
        for engines in ({}, {"postgres": complete["postgres"]}, {**complete, "other": complete["postgres"]}):
            with self.subTest(engines=engines), self.assertRaises(RuntimeError):
                release.require_complete(engines)

    def test_unreachable_server_and_authentication_errors_are_not_tls_qualification(self):
        for message in ("connection refused", "TLS connection timed out", "login failed", "executable missing"):
            with self.subTest(message=message), self.assertRaises(RuntimeError):
                release.require_tls_refusal(1, {"result": "unanswerable", "findings": [{"message": message}]})

    def test_certificate_diagnostic_needs_the_failure_exit_and_envelope(self):
        report = {"result": "unanswerable", "findings": [{"message": "invalid peer certificate: UnknownIssuer"}]}
        release.require_tls_refusal(1, report)
        release.require_tls_refusal(1, {**report, "findings": [{"message": "error performing TLS handshake"}]})
        for code, result in ((0, "unanswerable"), (2, "unanswerable"), (1, "ok"), (1, "findings")):
            with self.subTest(code=code, result=result), self.assertRaises(RuntimeError):
                release.require_tls_refusal(code, {**report, "result": result})

    def test_replaced_artifact_cannot_reach_any_product_command(self):
        class Replaced:
            windows = False
            bin = "/work/pbps"

            def exec(self, *args):
                return SimpleNamespace(stdout="b" * 64 + "  /work/pbps\n")

            def cli(self, *args, **kwargs):
                raise AssertionError("unverified artifact was executed")

        with self.assertRaisesRegex(RuntimeError, "differs from producer"):
            release.workload(Replaced(), "postgres", {}, "a" * 64)

    def test_process_failure_is_not_a_pass_and_redacts_fixture_password(self):
        with self.assertRaises(RuntimeError) as error:
            release.run(sys.executable, "-c", f"print({release.PASSWORD!r}); raise SystemExit(3)")
        self.assertIn("exited 3", str(error.exception))
        self.assertIn("[redacted]", str(error.exception))
        self.assertNotIn(release.PASSWORD, str(error.exception))

    def test_hung_consumer_has_a_finite_deadline(self):
        with self.assertRaisesRegex(RuntimeError, "deadline"):
            release.run(sys.executable, "-c", "import time; time.sleep(30)", timeout=0.1)


class Fetch(unittest.TestCase):
    """`fetch` with `run` replaced: what it asks Docker, in order."""

    IMAGE = release.IMAGES["mssql"]

    def recorded(self, present, pulls):
        """Replace `run` and `sleep`; `pulls` is each pull's outcome in turn."""
        calls, naps, outcomes = [], [], list(pulls)

        def run(*args, codes=(0,), timeout=90, **kwargs):
            calls.append((args, timeout))
            if args[:3] == ("docker", "image", "ls"):
                self.assertEqual(codes, (0,))
                return SimpleNamespace(returncode=0, stdout="sha256:0123\n" if present else "\n")
            outcome = outcomes.pop(0)
            if outcome is not None:
                raise RuntimeError(outcome)
            return SimpleNamespace(returncode=0)

        originals = release.run, release.time.sleep
        release.run, release.time.sleep = run, naps.append
        self.addCleanup(lambda: (setattr(release, "run", originals[0]), setattr(release.time, "sleep", originals[1])))
        return calls, naps

    def pulls(self, calls):
        return [(args, timeout) for args, timeout in calls if args[:2] == ("docker", "pull")]

    def test_an_image_the_host_holds_is_not_asked_of_the_registry(self):
        calls, naps = self.recorded(True, [])
        release.fetch(self.IMAGE)
        self.assertEqual(self.pulls(calls), [])
        self.assertEqual(naps, [])

    def test_an_absent_image_is_pulled_once_under_its_own_deadline(self):
        calls, naps = self.recorded(False, [None])
        release.fetch(self.IMAGE)
        self.assertEqual(self.pulls(calls), [(("docker", "pull", self.IMAGE), 600)])
        self.assertEqual(naps, [])

    def test_a_pull_that_fails_is_tried_again_after_a_pause(self):
        calls, naps = self.recorded(False, ["docker exceeded 600s deadline", "docker exited 1: TLS handshake timeout", None])
        release.fetch(self.IMAGE)
        self.assertEqual(len(self.pulls(calls)), 3)
        self.assertEqual(naps, [20, 20])

    def test_a_registry_that_never_answers_fails_by_the_image_and_its_last_words(self):
        calls, naps = self.recorded(False, ["docker exited 1: first", "docker exited 1: second", "docker exited 1: i/o timeout"])
        with self.assertRaises(RuntimeError) as error:
            release.fetch(self.IMAGE)
        self.assertEqual(len(self.pulls(calls)), 3)
        self.assertEqual(naps, [20, 20])
        self.assertIn(self.IMAGE, str(error.exception))
        self.assertIn("3 attempts", str(error.exception))
        self.assertIn("i/o timeout", str(error.exception))
        self.assertNotIn("first", str(error.exception))

    def test_a_daemon_that_cannot_list_images_is_not_read_as_an_absent_image(self):
        # Exit 1 is what Docker 29.1.3 gives for an unreachable daemon, the
        # same code `image inspect` gives for an absent image: the listing is
        # asked with no tolerated failure, so the real `run` raises on it.
        real, asked = release.run, []

        def run(*args, **kwargs):
            asked.append(args)
            self.assertEqual(args[:3], ("docker", "image", "ls"))
            return real(sys.executable, "-c", "import sys; print('failed to connect to the docker API', file=sys.stderr); sys.exit(1)", **kwargs)

        release.run = run
        self.addCleanup(lambda: setattr(release, "run", real))
        with self.assertRaisesRegex(RuntimeError, "exited 1: failed to connect"):
            release.fetch(self.IMAGE)
        self.assertEqual(len(asked), 1)

    def test_an_engine_container_is_created_only_after_its_image_is_local(self):
        for engine in release.IMAGES:
            with self.subTest(engine=engine), tempfile.TemporaryDirectory() as directory:
                image, calls = release.IMAGES[engine], []
                originals = release.run

                def run(*args, codes=(0,), timeout=90, **kwargs):
                    calls.append(args[:3])
                    if args[:3] == ("docker", "image", "ls"):
                        return SimpleNamespace(returncode=0, stdout="")
                    if args[:2] == ("docker", "create"):
                        self.assertIn(image, args)
                        raise RuntimeError("stop at create")
                    return SimpleNamespace(returncode=0)

                release.run = run
                try:
                    with self.assertRaisesRegex(RuntimeError, "stop at create"):
                        with release.linux_engine(engine, Path(directory), "net"):
                            self.fail("the fixture must not start")
                finally:
                    release.run = originals
                self.assertEqual([call[:2] for call in calls[:3]],
                                 [("docker", "image"), ("docker", "pull"), ("docker", "create")])
                self.assertEqual(calls[1], ("docker", "pull", image))


if __name__ == "__main__":
    unittest.main()
