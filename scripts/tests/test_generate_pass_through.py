"""Tests for scripts/generate-pass-through.py's pure parts (no database).

uv run python -m unittest discover -s scripts/tests
"""

import datetime as dt
import importlib.util
import sys
import tempfile
import tomllib
import unittest
from collections import Counter
from collections.abc import Sequence
from pathlib import Path
from types import ModuleType
from typing import Protocol

SCRIPT = Path(__file__).resolve().parent.parent / "generate-pass-through.py"


def load_script() -> ModuleType:
    """Import the hyphenated script as a module."""
    spec = importlib.util.spec_from_file_location("generate_pass_through", SCRIPT)
    if spec is None or spec.loader is None:
        raise ImportError(SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules["generate_pass_through"] = module
    spec.loader.exec_module(module)
    return module


gen = load_script()

KNOWN = {"VIC", "CLJ", "LBG", "ECR", "NXG", "SYD", "NWD", "BCY", "CYP", "WNW", "PUR"}


def train(operator: str, *path: str) -> object:
    """Build a Train."""
    return gen.Train(operator, tuple(path))


class LegLike(Protocol):
    """The fields of the script's Leg the tests read."""

    origin: str
    destination: str
    via: tuple[str, ...]
    runs: bool


def running(legs: Sequence[LegLike]) -> list[LegLike]:
    """Keep the legs trains run (not the breaks)."""
    return [leg for leg in legs if leg.runs]


def breaks(legs: Sequence[LegLike]) -> list[tuple[str, str]]:
    """Return the breaks as (from, to) pairs."""
    return [(leg.origin, leg.destination) for leg in legs if not leg.runs]


def bml() -> object:
    """Build a Brighton-Main-Line-shaped line: two London branches, then south."""
    return gen.Line("bml", frozenset({"SN"}), ("VIC", "CLJ", "LBG", "ECR", "PUR"))


def metro() -> object:
    """Build a metro line sharing Clapham Junction and London Bridge with it."""
    return gen.Line("metro", frozenset({"SN"}), ("CLJ", "WNW", "CYP", "LBG"))


class PassThroughGeneratorTest(unittest.TestCase):
    """The leg rules over synthetic trains."""

    def test_trains_from_rows_groups_in_path_order_and_drops_repeats(self) -> None:
        """Consecutive TIPLOCs of one CRS become one station."""
        rows = [
            ["2026-10-07 A1", "SN", "LBG"],
            ["2026-10-07 A1", "SN", "NXG "],
            ["2026-10-07 A1", "SN", "NXG"],
            ["2026-10-07 A1", "SN", "ECR"],
            ["2026-10-07 B2", "TL", "LBG"],
        ]
        trains = gen.trains_from_rows(rows)
        self.assertEqual(trains[0], gen.Train("SN", ("LBG", "NXG", "ECR")))
        self.assertEqual(trains[1], gen.Train("TL", ("LBG",)))

    def test_a_leg_gets_the_stations_its_trains_run_through(self) -> None:
        """Fast trains pass a few timing points; stopping trains list all."""
        trains = [
            *[train("SN", "LBG", "NXG", "SYD", "NWD", "ECR", "PUR")] * 5,
            train("SN", "LBG", "NXG", "BCY", "SYD", "NWD", "ECR", "PUR"),
            train("SN", "LBG", "NXG", "BCY", "SYD", "NWD", "ECR", "PUR"),
        ]
        index = gen.Index(trains)
        lines = [bml()]
        owned = gen.line_trains(index, lines)
        legs = running(gen.legs_for(index, owned["bml"], bml(), KNOWN))
        self.assertEqual(len(legs), 1)
        self.assertEqual((legs[0].origin, legs[0].destination), ("LBG", "ECR"))
        # The fuller record of the same route wins (2 of 7 trains >= 1/5).
        self.assertEqual(legs[0].via, ("NXG", "BCY", "SYD", "NWD"))

    def test_trains_running_the_other_way_give_the_same_leg(self) -> None:
        """A path from B to A is read backwards."""
        index = gen.Index([train("SN", "PUR", "ECR", "NWD", "SYD", "NXG", "LBG")])
        owned = gen.line_trains(index, [bml()])
        legs = running(gen.legs_for(index, owned["bml"], bml(), KNOWN))
        self.assertEqual(legs[0].via, ("NXG", "SYD", "NWD"))

    def test_a_branch_boundary_is_a_break(self) -> None:
        """Another line's train between two of this line's stations is not its own.

        The metro train reaches three bml stations (VIC, CLJ, LBG) but more
        of metro's, so bml's CLJ-LBG pair (a branch boundary in its station
        order) gets no stations and is recorded as a break, as are the pairs
        none of its trains runs between here.
        """
        trains = [
            train("SN", "VIC", "CLJ", "WNW", "CYP", "LBG"),
            train("SN", "LBG", "NXG", "SYD", "NWD", "ECR", "PUR"),
        ]
        index = gen.Index(trains)
        owned = gen.line_trains(index, [bml(), metro()])
        legs = gen.legs_for(index, owned["bml"], bml(), KNOWN)
        self.assertEqual(
            [(leg.origin, leg.destination) for leg in running(legs)], [("LBG", "ECR")]
        )
        self.assertEqual(breaks(legs), [("VIC", "CLJ"), ("CLJ", "LBG")])

    def test_unknown_crs_and_other_line_stations_are_left_out(self) -> None:
        """Only reference-table stations; a path through another stop is skipped."""
        index = gen.Index([train("SN", "LBG", "XJN", "NXG", "ECR", "PUR")])
        owned = gen.line_trains(index, [bml()])
        legs = running(gen.legs_for(index, owned["bml"], bml(), KNOWN))
        self.assertEqual(legs[0].via, ("NXG",))
        # LBG-ECR via PUR (a stop of the line) is not an adjacent pair.
        index = gen.Index([train("SN", "LBG", "PUR", "ECR", "VIC")])
        owned = gen.line_trains(index, [bml()])
        legs = gen.legs_for(index, owned["bml"], bml(), KNOWN)
        self.assertEqual(running(legs), [])
        self.assertIn(("LBG", "ECR"), breaks(legs))

    def test_crs_aliases_count_as_the_line_station(self) -> None:
        """A train calling at an alias CRS calls at the catalogue station.

        Liverpool South Parkway's high level is ALE in CIF; the line lists
        LPY with `ALE = "LPY"`. Without the alias neither leg touching LPY
        has a train, and both would be breaks.
        """
        line = gen.Line(
            "halton",
            frozenset({"AW"}),
            ("CTR", "RUN", "LPY", "LIV"),
            {"ALE": "LPY", "QQQ": "NOT"},
        )
        self.assertEqual(line.crs_aliases, {"ALE": "LPY"})
        trains = [
            train("AW", "CTR", "HSB", "FRD", "RUN", "DIT", "ALE", "EDH", "LIV"),
            train("AW", "LIV", "EDH", "ALE", "DIT", "RUN", "FRD", "HSB", "CTR"),
        ]
        index = gen.Index(trains)
        owned = gen.line_trains(index, [line])
        self.assertEqual(owned["halton"], {0, 1})
        known = {"HSB", "FRD", "DIT", "EDH", "ALE"}
        legs = gen.legs_for(index, owned["halton"], line, known)
        self.assertEqual(breaks(legs), [])
        self.assertEqual(
            [(leg.origin, leg.destination, leg.via) for leg in running(legs)],
            [
                ("CTR", "RUN", ("HSB", "FRD")),
                ("RUN", "LPY", ("DIT",)),
                ("LPY", "LIV", ("EDH",)),
            ],
        )
        # The same line without the alias: LPY is never reached.
        plain = gen.Line("halton", frozenset({"AW"}), ("CTR", "RUN", "LPY", "LIV"))
        owned = gen.line_trains(index, [plain])
        legs = gen.legs_for(index, owned["halton"], plain, known)
        self.assertEqual(breaks(legs), [("RUN", "LPY"), ("LPY", "LIV")])

    def test_load_lines_reads_crs_aliases(self) -> None:
        """A line file's `[crs_aliases]` table reaches the Line."""
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "a.toml").write_text(
                'id = "a"\noperators = ["AW"]\n[crs_aliases]\nale = "LPY"\n'
                '[[stations]]\ncrs = "RUN"\n[[stations]]\ncrs = "LPY"\n',
                encoding="utf-8",
            )
            Path(tmp, "b.toml").write_text(
                'id = "b"\noperators = ["AW"]\n[[stations]]\ncrs = "RUN"\n',
                encoding="utf-8",
            )
            lines = gen.load_lines(Path(tmp))
        self.assertEqual([line.crs_aliases for line in lines], [{"ALE": "LPY"}, {}])

    def test_route_of_prefers_the_most_common_path(self) -> None:
        """A different, rarer route never replaces the common one."""
        paths = Counter({("NXG", "SYD"): 10, ("BCY",): 9, ("NXG", "SYD", "NWD"): 1})
        self.assertEqual(gen.route_of(paths), (("NXG", "SYD"), 10))

    def test_a_train_that_runs_along_the_line_fills_in_its_stations(self) -> None:
        """Another line's stopping train records what this line's trains pass.

        The main line lists every stop, so the stopping trains fit it best.
        The west line's own trains record no station on the shared track. A
        train by another route is not a fuller record, though it is as common.
        """
        west = gen.Line("west", frozenset({"SW"}), ("WAT", "WOK", "BSK", "SAL"))
        main = gen.Line(
            "main", frozenset({"SW"}), ("WAT", "WOK", "BKO", "FLE", "BSK", "WIN")
        )
        loop = gen.Line("loop", frozenset({"SW"}), ("WAT", "GLD", "ALT", "HOK", "BSK"))
        trains = [
            *[train("SW", "WAT", "WOK", "BSK", "SAL")] * 5,
            *[train("SW", "WAT", "WOK", "BKO", "FLE", "BSK")] * 2,
            *[train("SW", "WAT", "WOK", "GLD", "ALT", "HOK", "BSK")] * 2,
        ]
        index = gen.Index(trains)
        lines = [west, main, loop]
        owned = gen.line_trains(index, lines)
        self.assertEqual(owned["west"].intersection(range(5, 9)), set())
        known = {"BKO", "FLE", "GLD", "ALT", "HOK"}
        legs = gen.legs_for(index, owned["west"], west, known, lines)
        self.assertEqual(
            [(leg.origin, leg.destination, leg.via) for leg in legs],
            [("WOK", "BSK", ("BKO", "FLE"))],
        )

    def test_runs_along_needs_every_station_in_order_once(self) -> None:
        """Three stations, none skipped, no reversal."""
        line = gen.Line("a", frozenset({"SN"}), ("AAA", "BBB", "CCC", "DDD"))
        for path, along in [
            (("AAA", "XXX", "BBB", "CCC"), True),
            (("DDD", "CCC", "BBB"), True),
            (("AAA", "BBB"), False),
            (("AAA", "CCC", "DDD"), False),
            (("BBB", "AAA", "BBB", "CCC"), False),
        ]:
            self.assertIs(gen.runs_along(line, train("SN", *path)), along, path)

    def test_kept_legs_and_losses(self) -> None:
        """`--keep` puts a leg back as the file has it; losses are listed."""
        line = gen.Line("a", frozenset({"SN"}), ("AAA", "BBB", "CCC", "DDD"))
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp, "pass-through.toml")
            output.write_text(
                'source_dates = []\n[lines.a]\nAAA-BBB = ["XXX", "DDD"]\n'
                'CCC-DDD = ["YYY", "ZZZ"]\n',
                encoding="utf-8",
            )
            previous = gen.previous_legs(output, [line])["a"]
        new = [
            gen.Leg("AAA", "BBB", (), runs=False),
            gen.Leg("BBB", "CCC", (), runs=False),
            gen.Leg("CCC", "DDD", ("ZZZ",)),
        ]
        self.assertEqual(
            list(gen.losses("a", new, previous)),
            [
                "a:AAA-BBB is now a break",
                "a:BBB-CCC is now a break",
                "a:CCC-DDD loses YYY",
            ],
        )
        kept = gen.keep_legs(line, new, previous, {"AAA-BBB", "BBB-CCC"})
        # DDD is one of the line's own stations; BBB-CCC ran with none between.
        self.assertEqual(
            kept,
            [gen.Leg("AAA", "BBB", ("XXX",)), gen.Leg("CCC", "DDD", ("ZZZ",))],
        )
        with self.assertRaises(SystemExit):
            gen.keep_legs(line, new, previous, {"AAA-CCC"})

    def test_render_is_deterministic_toml(self) -> None:
        """Sorted lines, legs in order, parseable, with a generated header."""
        legs = {
            "zeta": [gen.Leg("AAA", "BBB", ("CCC",))],
            "alpha": [
                gen.Leg("LBG", "ECR", ("NXG", "NWD")),
                gen.Leg("CLJ", "LBG", (), runs=False),
            ],
            "empty": [],
            "breaks-only": [gen.Leg("VIC", "CLJ", (), runs=False)],
        }
        dates = [dt.date(2026, 10, 7), dt.date(2026, 10, 10)]
        text = gen.render(legs, dates)
        self.assertEqual(text, gen.render(legs, dates))
        self.assertTrue(text.startswith("# GENERATED FILE"))
        parsed = tomllib.loads(text)
        self.assertEqual(parsed["source_dates"], ["2026-10-07", "2026-10-10"])
        self.assertEqual(list(parsed["lines"]), ["alpha", "zeta"])
        self.assertEqual(parsed["lines"]["alpha"]["LBG-ECR"], ["NXG", "NWD"])
        self.assertEqual(
            parsed["breaks"], {"alpha": ["CLJ-LBG"], "breaks-only": ["VIC-CLJ"]}
        )

    def test_the_checked_in_file_is_in_the_generated_format(self) -> None:
        """lines/generated/pass-through.toml parses and names only real lines."""
        text = gen.OUTPUT.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("# GENERATED FILE"))
        parsed = tomllib.loads(text)
        line_ids = {line.id for line in gen.load_lines(gen.LINES_DIR)}
        self.assertLessEqual(set(parsed["lines"]), line_ids)


if __name__ == "__main__":
    unittest.main()
