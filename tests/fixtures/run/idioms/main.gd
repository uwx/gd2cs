extends Node

const Shape := preload("res://shape.gd")

enum Mode { SLOW = 2, FAST = 5 }

class Point:
	var at := Vector3(1, 2, 3)
	var frame := Transform3D(Basis(), Vector3(4, 5, 6))
	var names: Array = ["a", "b"]

	func ready_to_go() -> bool:
		return false


class Item extends RefCounted:
	var size: int
	var owner_name: String
	static var made := 0

	func _init(n: int, who = str("item", made)) -> void:
		made += 1
		size = n
		owner_name = who


class Special extends Item:
	var extra := 0

	func _init(n: int) -> void:
		extra = n * 2
		super._init(n + 1, "special")


class Gauge extends RefCounted:
	var level: int:
		get: return get_level()
		set(v): set_level(v)
	var _raw := 1

	func get_level() -> int:
		return _raw

	func set_level(v: int) -> void:
		_raw = v * 10


class Log extends RefCounted:
	var lines: Array = []

	func note(text: String, times: int = 2, mark := "!") -> void:
		for i in times:
			lines.append(text + mark)


signal poked(who: String)

var hits := 0


func _ready() -> void:
	precedence()
	division()
	packed()
	scene_values()
	dynamic()
	values()
	files()
	signals()
	get_tree().quit()


func p(value) -> void:
	print("@@ ", value)


func precedence() -> void:
	var q := Point.new()
	var o := Vector3(10, 10, 10)
	p(o - q.frame.origin * 2.0)
	p(-q.frame.origin.x)
	p("%d names" % q.names.size())
	p(not q.at.is_normalized() and not q.names.is_empty())
	p(o.x + q.frame.basis.x.x * 3.0 - q.at.y)
	p(2 ** 3 * 2 + 7 % 4 | 8)
	var n: Node = self
	var none: Node2D = n as Node2D if n is Node2D else null
	p(none == null)
	p(1 if q.ready_to_go() else 2 if q.names.has("a") else 3)


func division() -> void:
	var a := 1
	var b := 4
	p(float(a) / float(b))
	p(a / b)
	p(float(b) / 8)


#region helpers
func _grow(list: PackedInt32Array, n: int) -> void:
	for i in range(n):
# a comment in the first column does not end the function
		list.append(i * i)


func _grow_twice(list: PackedInt32Array) -> void:
	_grow(list, 2)
	_grow(list, 3)
#endregion


func packed() -> void:
	var list := PackedInt32Array()
	_grow_twice(list)
	p(list)
	var store := {"bytes": PackedByteArray([1, 2, 3])}
	_blacken(store)
	p(store["bytes"])
	var groups: Array = [PackedInt32Array(), PackedInt32Array()]
	groups[1].append(7)
	p(groups)
	p(PackedByteArray([1, 2]) == PackedByteArray([1, 2]))
	p(PackedByteArray([1, 2]) != PackedByteArray([1, 3]))


func _blacken(store: Dictionary) -> void:
	var bytes: PackedByteArray = store["bytes"]
	for i in bytes.size():
		if i == 2:
			return
		bytes[i] = 0


func scene_values() -> void:
	var shape: Shape = $Shape
	p(shape.corners)
	p(shape.label)
	var copy := shape.duplicate() as Shape
	p([copy.corners, copy.label, copy.position])
	copy.free()
	var saved = load("res://saved.scn").instantiate()
	p([saved.corners, saved.label])
	saved.free()


func dynamic() -> void:
	var log = Log.new()
	log.note("one")
	log.note("two", 1)
	log.note("three", 1, "?")
	p(log.lines)
	p(log.has_method("note"))
	var gauge = Gauge.new()
	gauge.level = 3
	p([gauge.level, gauge.get_level()])
	var late := Node.new()
	late.set_script(load("res://late.gd"))
	late.name = "Late"
	p([late.get("tag"), late.name])
	late.free()
	var holder = Sprite2D.new()
	p(holder.texture == null)
	p(holder.get("texture") == null)
	holder.free()
	var t = Transform3D(Basis(), Vector3.ONE)
	p(t * t * Vector3.RIGHT)
	var c = Color(0.25, 0.5, 0.75)
	p(c.b)
	c.g = 1.0
	p(c)


func values() -> void:
	p("%s|%s" % [[1, 2], Mode.FAST])
	p("%s" % [[1, 2]])
	p([Mode.SLOW, Mode.keys(), Mode.FAST == 5])
	var items := [Item.new(1), Item.new(2, "me"), Special.new(3)]
	for i in items:
		p([i.size, i.owner_name, i is Special, is_instance_of(i, Item)])
	var kind = Item
	p([is_instance_of(items[2], kind), is_instance_of(self, kind), kind.new(6, "k").size])
	p([char(65), ord("B"), Color8(255, 0, 51)])
	p(hash("gd2cs"))
	p(instance_from_id(get_instance_id()) == self)
	p(clampf(5, 0.0, 1.5) + absf(-2))
	p("abc".substr(1) + "7".lpad(3, "0") + String(&"name").to_upper())
	p(Vector3.AXIS_Y)
	var limit = 3
	p(max(limit, 5) - min(limit, 2.5))


func files() -> void:
	var path := "user://gd2cs_idioms.txt"
	_write(path)
	p(FileAccess.get_file_as_string(path))
	DirAccess.remove_absolute(path)


func _write(path: String) -> void:
	var f := FileAccess.open(path, FileAccess.WRITE)
	if not f:
		return
	f.store_string("written")
	f.store_buffer("!".to_ascii_buffer())


func signals() -> void:
	poked.connect(_on_poked.bind(2))
	p(poked.is_connected(_on_poked.bind(2)))
	poked.emit("a")
	poked.disconnect(_on_poked.bind(2))
	poked.emit("b")
	p(hits)
	poked.connect(func(who): if who == "c": hits += 0; p(who))
	poked.emit("c")
	poked.emit("d")


func _on_poked(_who: String, by: int) -> void:
	hits += by
