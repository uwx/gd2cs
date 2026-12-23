extends Node


func sign_of(x: int) -> String:
	if x > 0:
		return "plus"
	elif x < 0:
		return "minus"


func both(x: int) -> int:
	if x > 0:
		return 1
	else:
		return 2
