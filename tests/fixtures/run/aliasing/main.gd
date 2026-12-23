extends Node

@export var start_value := 0

var items = []
var table = {"count": 0}
var log_lines: Array[String] = []

var clamped := 0:
	set(value):
		clamped = min(value, 10)

var doubled: int:
	get:
		return clamped * 2


func _ready():
	emit("start %d" % start_value)
	var alias = items
	alias.append(1)
	grow(items)
	emit(str(items.size()))
	var same = table
	same["count"] += 5
	emit(str(table["count"]))
	clamped = 50
	emit(str(clamped) + " " + str(doubled))
	$Actor.step()
	$Actor.step(2)
	Globals.add_score(4)
	Globals.score += 1
	emit(str(Globals.score))
	var values = [0, "", [], {}, null, 1, "a", [0], Vector2.ZERO, Vector2.ONE]
	var truthy = ""
	for v in values:
		truthy += "1" if v else "0"
	emit(truthy)
	log_lines.append("x")
	log_lines.append("y")
	emit(", ".join(log_lines))
	var lambdas = []
	for i in 3:
		lambdas.append(func(): return i * 10)
	for l in lambdas:
		emit(str(l.call()))
	var v = Vector2(1, 2)
	v.x += 4
	emit(str(v.x + v.y))
	emit(str(7 / 2) + " " + str(7.0 / 2) + " " + str(-7 % 3))
	emit(describe(3) + describe(-1) + describe(0))
	get_tree().quit()


func grow(list):
	list.append(2)
	list.append(3)


func describe(n: int) -> String:
	match n:
		0:
			return "zero"
		var m when m < 0:
			return "neg"
	return "pos"


func emit(text):
	print("@@ ", text)


func _on_actor_moved(distance):
	emit("moved " + str(int(distance)))
