# flags: --lower
extends Node

var _config = {"hp": 5, "title": "boss"}
var _point = {"x": 1, "y": 2}
var _scores = {}
var _fixed = [1, 2, 3]
var _queue = []
var _pair = [1, "one"]


func _ready():
	_config["hp"] -= 1
	_config.title = "minion"
	var sum: int = _point["x"] + _point.y
	_scores["a"] = 1
	_scores["b"] = _scores.get("a", 0) + 1
	for key in _scores:
		sum += _scores[key]
	_fixed[0] = _fixed[1] + _fixed.size()
	_queue.append(1)
	_queue.push_back(2)
	_queue.erase(1)
	while not _queue.is_empty():
		sum += _queue.pop_back()
	var copy = _fixed.duplicate()
	copy.sort()
	sum += _pair[0]
	sum += total([4, 5])


func total(values: Array) -> int:
	var out := 0
	for v in values:
		out += v
	return out
