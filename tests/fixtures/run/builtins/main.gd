extends Node

signal fired(value: int)
signal quiet

var log_lines := ""


func _ready():
	fired.connect(_on_fired.bind("bound"))
	fired.connect(_on_plain.unbind(1))
	p(str(fired.has_connections()) + str(quiet.has_connections()) + str(fired.get_connections().size()))
	fired.emit(5)
	p(log_lines)
	var add := Callable(self, "_sum")
	p(str(add.bindv([2, 3]).call(1)))
	var bytes := PackedByteArray([0, 0, 0, 0, 0, 0, 0, 0])
	bytes.encode_u32(0, 70000)
	bytes.encode_float(4, 1.5)
	p(str(bytes.decode_u32(0)) + " " + str(bytes.decode_float(4)) + " " + bytes.hex_encode())
	bytes.encode_var(0, 7)
	p(str(bytes.decode_var(0)))
	var singles := PackedFloat32Array([1.5, 2.5])
	singles.append(3.5)
	singles[0] = 0.25
	p(str(singles.count(2.5)) + str(singles.bsearch(3.5)) + str(singles.erase(2.5)) + str(singles.size()) + " " + str(singles[0] + singles[1]))
	var doubles := PackedFloat64Array([1.5])
	doubles.append(2.0)
	p(str(doubles[0] + doubles[1]) + " " + str(doubles.to_byte_array().to_float64_array()[1]))
	var path := ^"a/b:c"
	p(str(path.slice(1)) + " " + str(path.hash() > 0))
	var key: StringName = &"abc"
	p(str(key.length()) + str(key.begins_with("a")) + key.to_upper())
	var d := {"b": 2, "a": 1}
	d.sort()
	p(str(d.keys()) + str(d.find_key(2)) + str(d.get_or_add("z", 9)) + str(d.size()))
	p(String.humanize_size(2048) + " " + "a_b".validate_filename() + str("ab".to_wchar_buffer()))
	var cell := Vector2i(3, -4)
	p(str(cell.abs()) + str(cell.length_squared()) + " " + str(cell.length()) + str(cell.maxi(0)))
	var area := Rect2i(0, 0, 4, 4)
	p(str(area.has_point(Vector2i(1, 1))) + str(area.grow(1)) + str(area.get_center()))
	var basis := Basis()
	p(str(basis.get_scale()) + str(Color()))
	get_tree().quit()


func _sum(a, b, c):
	return a * 100 + b * 10 + c


func _on_fired(value, tag):
	log_lines += str(value) + tag + ";"


func _on_plain():
	log_lines += "plain;"


func p(text):
	print("@@ ", text)
