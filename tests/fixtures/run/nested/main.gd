extends Node
# Collections inside collections, records with missing keys, and shapes that must stay as they are.


class Item:
	var id := 0

	func _init(p_id: int) -> void:
		id = p_id


var cells: Dictionary = {}
var counter := 0
var registry := {"items": [], "by_name": {}, "count": 0}


func _ready():
	grid()
	layers()
	optional()
	registers()
	aliases()
	stays()
	recursion()
	order()
	bytes()
	get_tree().quit()


func grid():
	for i in 6:
		var key := Vector3i(i % 2, 0, i % 3)
		if not cells.has(key):
			cells[key] = [] as Array[Item]
		cells[key].append(Item.new(i))
	cells[Vector3i(0, 0, 0)].append(Item.new(9))
	for x in 2:
		for z in 3:
			var list: Array = cells[Vector3i(x, 0, z)]
			var text := ""
			for item: Item in list:
				text += str(item.id) + ","
			print("@@ ", x, " ", z, " ", list.size(), " ", text)


func make_layers(n: int) -> Array:
	var out: Array = []
	for i in n:
		out.append({"name": "layer%d" % i, "points": [i, i + 1], "color": Color(i, 0, 0), "weight": i * 0.5})
	return out


func layers():
	var data := make_layers(3)
	var total := 0.0
	for ld in data:
		var c: Color = ld.get("color", Color.WHITE)
		total += ld.weight + c.r
		ld["weight"] += 1.0
		for p in ld["points"]:
			total += p
		ld.points.append(100)
	print("@@ ", total, " ", data.size(), " ", data[1]["points"].size(), " ", data[2].weight, " ", data[0].name)
	var last = data.pop_back()
	print("@@ ", last.name, " ", last["points"][2], " ", data.size())
	var matrix := [[1, 2], [3, 4], [5, 6]]
	matrix[1][0] = 30
	print("@@ ", matrix[1][0] + matrix[2][1], " ", matrix.size(), " ", matrix[0].size())


func probe(x: float) -> Dictionary:
	if x < 0.0:
		return {"hit": false}
	if x > 100.0:
		return {"hit": false, "note": "far"}
	return {"hit": true, "distance": x * 2.0, "point": Vector2(x, x), "steps": 3}


func optional():
	for x in [-1.0, 0.0, 5.0, 500.0]:
		var r := probe(x)
		if r["hit"]:
			print("@@ ", "hit ", r["distance"], " ", r.point, " ", r["steps"] + 1)
		print("@@ ", r.get("distance", INF), " ", r.get("note", "none"), " ", r.get("steps", -1), " ", r.has("point"), " ", "distance" in r, " ", r.has("hit"))


func register(name: String, value: int) -> void:
	registry["items"].append({"name": name, "value": value})
	if not registry["by_name"].has(name):
		registry["by_name"][name] = []
	registry.by_name[name].append(value)
	registry["count"] += 1


func registers():
	register("a", 1)
	register("b", 2)
	register("a", 3)
	print("@@ ", registry["count"], " ", registry.items.size(), " ", registry["by_name"]["a"].size(), " ", registry["items"][2].value)


func aliases():
	# Inner collections are shared, not copied.
	var rows := [[1], [2]]
	var first = rows[0]
	first.append(5)
	var copy := rows.duplicate()
	copy[1].append(6)
	copy.append([7])
	print("@@ ", rows[0].size(), " ", rows[1].size(), " ", rows.size(), " ", copy.size())
	var group := {"list": [1, 2]}
	var other := {"list": group["list"]}
	other["list"].append(3)
	print("@@ ", group.list.size())


func stays():
	var compared := [[1, 2], [3]]
	print("@@ ", compared.has([3]), " ", compared.find([1, 2]), " ", [9] in compared)
	var mixed := [1, [2, 3], "x"]
	print("@@ ", mixed, " ", mixed[1][0])
	var shown := {"a": [1, 2], "b": {"c": 3}}
	print("@@ ", shown)
	var nulls := {"node": null, "n": 1}
	print("@@ ", nulls.get("node", 5), " ", nulls.get("missing", 5))
	var maybe := {"v": 1}
	if cells.size() > 100:
		maybe = {}
	print("@@ ", maybe.is_empty(), " ", maybe.get("v", 2))
	for list in {"k": [1, 2]}.values():
		print("@@ ", list.size())


func recursion():
	var root := {"name": "root", "children": []}
	root["children"].append({"name": "leaf", "children": []})
	root["children"][0]["children"].append({"name": "deep", "children": []})
	print("@@ ", depth(root))


func depth(node: Dictionary) -> int:
	var best := 0
	for child in node["children"]:
		best = maxi(best, depth(child))
	return best + 1


func next() -> int:
	counter += 1
	return counter


func order():
	var r := {"z": next(), "a": next(), "m": next()}
	print("@@ ", r["a"], " ", r["m"], " ", r["z"])


func bytes():
	# Decoding stops at the first NUL, also when the text is a key.
	var name := "tag".to_ascii_buffer()
	name.resize(8)
	var found := {}
	found[name.get_string_from_ascii()] = 1
	found[name.get_string_from_utf8()] = 2
	print("@@ ", found.size(), " ", found.has("tag"), " ", name.get_string_from_utf8().length())
	var f := FileAccess.open("user://gd2cs_nested.bin", FileAccess.WRITE)
	f.store_32(0xFFFFFFF0)
	f.close()
	f = FileAccess.open("user://gd2cs_nested.bin", FileAccess.READ)
	var value := f.get_32()
	print("@@ ", value, " ", value > 0)
	var fmt := FileAccess.get_file_as_bytes("user://gd2cs_nested.bin")
	print("@@ ", fmt.size())
