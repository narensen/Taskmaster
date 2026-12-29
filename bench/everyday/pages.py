"""Two more pages for the everyday jobs, beside the ones in ../real-tasks/sites.py."""
import sys
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.parse import parse_qs

sys.path.insert(0, str(Path(__file__).parent.parent / "real-tasks"))
import sites

# train, leaves, arrives, price
TRAINS = [("AP 121", "06:30", "09:21", "34.20"), ("IC 521", "07:30", "10:46", "27.90"), ("IC 527", "08:09", "11:52", "21.50"),
          ("R 4401", "08:20", "12:35", "14.10"), ("AP 125", "09:00", "11:58", "31.80"), ("IC 531", "10:30", "13:44", "19.40")]


def handler(world):
    class H(sites.handler(world)):
        def do_GET(self):
            if self.path == "/trains":
                world.page_reads.append(self.path)
                rows = "".join("<tr>" + "".join(f"<td>{x}</td>" for x in t[:3]) + f"<td>{t[3]} EUR</td></tr>" for t in TRAINS)
                return self.page(f"<title>Trains</title><h1>Lisbon to Porto</h1><table><tr><th>Train</th><th>Leaves</th><th>Arrives</th><th>Price</th></tr>{rows}</table>")
            if self.path == "/signup":
                world.page_reads.append(self.path)
                done = "<p role=status>You are signed up.</p>" * bool(world.signups)
                return self.page(
                    f"<title>Pottery course</title><h1>Pottery course</h1>{done}<form method=post>"
                    "<p><label>Name <input name=name required></label></p><p><label>Email <input name=email type=email required></label></p>"
                    "<p><label>Class <select name=class><option value=morning>Morning, 9:00</option><option value=evening>Evening, 18:30</option></select></label></p>"
                    "<p>Lunch <label><input type=radio name=food value=any checked> Everything</label> <label><input type=radio name=food value=vegetarian> Vegetarian</label></p>"
                    "<p><label><input type=checkbox name=newsletter value=yes checked> Send me the newsletter</label></p><button>Sign up</button></form>")
            super().do_GET()

        def do_POST(self):
            if self.path != "/signup":
                return super().do_POST()
            form = parse_qs(self.rfile.read(int(self.headers.get("content-length", 0))).decode())
            world.signups.append({k: v[0] for k, v in form.items()})
            self.page("", code=303, extra=[("location", "/signup")])

    return H


def start():
    world = sites.World()
    world.signups = []
    server = sites._Server(("127.0.0.1", 0), handler(world))
    world._server = server
    Thread(target=server.serve_forever, daemon=True).start()
    return world, f"http://127.0.0.1:{server.server_port}"
