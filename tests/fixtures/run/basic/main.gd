extends Node2D

signal hit(amount)

enum State { IDLE, RUN = 5, JUMP }
const LIMIT := 3
@export var speed: float = 4.0
@onready var child = $Child
var _count = 0
var health = 10:
	set(v):
		health = clamp(v, 0, 100)
	get:
		return health
var scores = [3, 1, 2]
var stats = {"hp": 5, "name": "bob"}
var state := State.IDLE


func _ready():
	p(defaults(1, 2))
	p(defaults(1, 2, 3))
	p(fresh())
	p(fresh())
	position.x += 2.5
	child.position.y = 7
	p(position)
	p(child.position)
	for i in range(LIMIT):
		_count += i
	for i in 3:
		_count += 1
	p(_count)
	health = 500
	p(health)
	hit.connect(_on_hit)
	hit.emit(4)
	p(_count)
	p(classify(1))
	p(classify(State.RUN))
	p(classify("x"))
	p(classify([1, 2]))
	scores.sort()
	scores.append(9)
	p(scores)
	p(scores.size())
	p(scores[-1])
	p(stats["hp"] + 1)
	stats["hp"] += 2
	p(stats.hp)
	var name_text = "n=%d %s" % [_count, stats["name"]]
	p(name_text)
	var v = 5
	v = v + 2.5
	p(v)
	if scores and not stats.is_empty():
		p("truthy")
	state = State.JUMP
	p(state)
	p(State.keys())
	var f = func(a): return a * 2
	p(f.call(21))
	var r = await wait_frame()
	p(r)
	var made = Thing.new(3)
	p(made.double())
	p(made is Thing)


func p(value):
	print("@@ ", value)


func defaults(a, b = 1, c = 0):
	return a * 100 + b * 10 + c


func fresh(list = []):
	list.append(1)
	return list.size()


func wait_frame() -> int:
	await get_tree().process_frame
	return 42


func classify(x):
	match x:
		1:
			return "one"
		State.RUN:
			return "run"
		[var a, var b]:
			return a + b
		var other when other is String:
			return "string " + other
		_:
			return "?"


func _on_hit(amount):
	_count += amount


func _on_timer_timeout():
	p("timeout")
	get_tree().quit()


class Thing:
	var base = 0

	func _init(b):
		base = b

	func double():
		return base * 2
